//! The lock-free mount-prefix filter and the host-passthrough fast path
//! (spec 11 §2.2, spec 22 §3.7; tebako#1447).
//!
//! The shim's routing rule (spec 07 §8, `libtfs-preload`'s `route`
//! module) sends every intercepted path through the engine, and the
//! engine's state is one process-global `RwLock<FsContext>`: correct,
//! and a shared exclusive-free but still contended cacheline for every
//! `stat` a multi-threaded interpreter makes of a HOST path. The engine
//! already answers such a path in one line — "no mount owns it, the
//! policy allows the fall-through" — so the filter answers it without
//! the lock.
//!
//! ## What the filter is
//!
//! A fixed-size, seqlock-published set of 64-bit prefix hashes: every
//! mount point (tagged a mount point) and every strict ancestor of a
//! mount point (tagged a boundary ancestor — the synthesized-directory
//! case, spec 17 §1). A probe walks the caller's path COMPONENT BY
//! COMPONENT, hashing each cumulative prefix once, and answers:
//!
//! - [`Verdict::Outside`] — no mount point is a prefix of the path and
//!   the path is not an ancestor of any mount point: the engine would
//!   answer the host passthrough, and so does the caller, with no lock;
//! - [`Verdict::Slow`] — possibly covered (or the spelling is not one
//!   the filter reasons about): take the engine path, unchanged.
//!
//! A hash collision can only produce `Slow` (a false positive), never
//! an `Outside`: the filter is an OPTIMISATION, and the jail stays
//! authoritative. `Outside` is returned only when the bound host policy
//! PROVABLY allows the fall-through for every path — [`HostPolicy::
//! never_denies`] (the open default, no grants, no airgap, not the
//! record policy) — so a jailed process takes the engine path for every
//! call and the deny/grant decision, its errno and its audit-journal
//! line are the engine's, bit for bit.
//!
//! ## What it does NOT do
//!
//! - It never answers a VFS call. A mount at `/` covers every absolute
//!   path, so the filter answers `Slow` for all of them — honest: the
//!   engine must consult the image.
//! - It does not cache descriptors. A path→fd memo would alias one
//!   open-file description across opens (POSIX: two opens own
//!   independent offsets); the engine's fd table IS the descriptor
//!   state and stays the only owner. What is memoised is the ROUTE
//!   VERDICT (a bounded per-thread table, [`note_host`]), which is a
//!   function of the mount table and the policy alone — the generation
//!   counter invalidates every entry when either changes.
//! - It does not change the trace bus or the waterfall counters: the
//!   host-passthrough `open`/`stat` events and the spec 25 §9 counters
//!   are emitted here with the shapes the engine emits, so a capture or
//!   a `tebako trace run --timing` waterfall reads the same stream
//!   before and after (the difference it shows is wall time, which is
//!   the point).
//!
//! ## Publication
//!
//! The owner is [`crate::context::FsContext`], the mount table's one
//! owner: every mount-table or policy mutation republishes ([`publish`]
//! is called under the context's exclusive guard, so the writer is
//! serialized by that guard and the seqlock's odd epoch is the reader's
//! protection). The static state's initial value is the initial
//! context's — no mounts, the open policy — so a process that never
//! mutates anything reads a correct filter (and a shim with no mounts
//! and no jail fast-paths every host path).
//!
//! The filter is PROCESS state of the process-global context
//! ([`crate::context::context`]): `FsContext::new()` is private to the
//! context module and the only other construction sites are its own
//! unit tests, so no shipped consumer can publish a filter from a table
//! the rest of the process does not use. A test that builds a local
//! context does publish, and the direction is safe: the worst case is a
//! `Slow` verdict, never an `Outside` the global table would refuse.
//!
//! Pure safe Rust, no allocation on the probe path (the walk is over the
//! caller's bytes; the memo is the only allocator and only on a miss).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tebako_json::Value;

use crate::policy::HostAccess;
use crate::trace;

/// The hash set's capacity: a mount table is a handful of points plus
/// their ancestors. Past half-fill the filter saturates (every probe
/// answers `Slow`) — a bigger table is a slower table.
const SLOTS: usize = 64;

/// The per-thread verdict memo's slots (direct-mapped, one path each).
const MEMO_SLOTS: usize = 32;

/// The seqlock epoch: even = stable, odd = a publication in flight. The
/// generation a memo entry is keyed by is `SEQ / 2`.
static SEQ: AtomicU64 = AtomicU64::new(2);
/// The prefix-hash set. A slot holds a key (`hash | 1`); 0 = empty.
static HASHES: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
/// The set could not hold every prefix: every probe answers `Slow`.
static SATURATED: AtomicBool = AtomicBool::new(false);
/// The bound policy provably allows every uncovered host path
/// (`HostPolicy::never_denies`).
static POLICY_OPEN: AtomicBool = AtomicBool::new(true);
/// The mount table is non-empty (the `no-mounts` trace-event shape).
static HAS_MOUNTS: AtomicBool = AtomicBool::new(false);
/// Every mount is read-only (no COW overlay can change what a mount
/// holds under a fixed mount table — the verdict memo's precondition).
static ALL_READ_ONLY: AtomicBool = AtomicBool::new(true);

// FNV-1a, three seeds: one hash space per tag so a mount point and a
// boundary ancestor never share a slot by construction.
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
const MOUNT_SEED: u64 = 0x7465_6261_6b6f_2d6d; // "tebako-m"
const ANCESTOR_SEED: u64 = 0x7465_6261_6b6f_2d61; // "tebako-a"
const MEMO_SEED: u64 = 0x7465_6261_6b6f_2d76; // "tebako-v"

/// A probe's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// No mount covers the path and no mount lives below it: the engine
    /// would answer the host passthrough (and the policy allows it).
    Outside,
    /// Possibly covered, a boundary ancestor, a spelling the filter does
    /// not reason about, or a journaling/jailed policy: ask the engine.
    Slow,
}

// ---------------------------------------------------------------------
// Hashing
// ---------------------------------------------------------------------

const fn fnv_byte(h: u64, b: u8) -> u64 {
    (h ^ b as u64).wrapping_mul(FNV_PRIME)
}

fn fnv_bytes(seed: u64, bytes: &[u8]) -> u64 {
    let mut h = seed;
    for &b in bytes {
        h = fnv_byte(h, b);
    }
    h
}

/// A slot key: the hash forced non-zero (0 marks an empty slot).
fn key(h: u64) -> u64 {
    h | 1
}

// ---------------------------------------------------------------------
// Publication (the writer: the context's exclusive guard)
// ---------------------------------------------------------------------

fn insert(h: u64) -> bool {
    let mut idx = (h as usize) & (SLOTS - 1);
    for _ in 0..SLOTS {
        let slot = &HASHES[idx];
        let cur = slot.load(Ordering::Relaxed);
        if cur == 0 {
            slot.store(h, Ordering::Relaxed);
            return true;
        }
        if cur == h {
            return true;
        }
        idx = (idx + 1) & (SLOTS - 1);
    }
    false
}

/// One mount point's spellings: the point itself (trailing slashes
/// trimmed — the engine's `path_is_in_mount` accepts both, and a trimmed
/// spelling only ever adds a false positive) and its strict ancestors.
/// `None` = the point is not one the filter reasons about (a bare drive
/// spelling, an empty component): the whole filter saturates.
fn insert_mount_point(point: &str) -> Option<()> {
    if !point.starts_with('/') {
        return None;
    }
    let trimmed = point.trim_end_matches('/');
    let point = if trimmed.is_empty() { "/" } else { trimmed };
    if !insert(key(fnv_bytes(MOUNT_SEED, point.as_bytes()))) {
        return None;
    }
    // The root is every absolute mount's ancestor (and every absolute
    // path's first prefix).
    if !insert(key(fnv_bytes(ANCESTOR_SEED, b"/"))) {
        return None;
    }
    let bytes = point.as_bytes();
    let mut pos = 1;
    while pos < bytes.len() {
        match bytes[pos..].iter().position(|&b| b == b'/') {
            Some(off) => {
                let end = pos + off;
                if end == pos {
                    return None; // an empty component: not a spelling we reason about
                }
                if !insert(key(fnv_bytes(ANCESTOR_SEED, &bytes[..end]))) {
                    return None;
                }
                pos = end + 1;
            }
            None => break,
        }
    }
    Some(())
}

/// Republish the filter from the mount table and the bound policy. The
/// caller holds the context's exclusive guard (the writer is serialized
/// by it); readers are protected by the seqlock epoch.
pub fn publish(points: &[&str], never_denies: bool, all_read_only: bool) {
    let seq = SEQ.load(Ordering::Relaxed);
    SEQ.store(seq.wrapping_add(1), Ordering::Release);
    for slot in HASHES.iter() {
        slot.store(0, Ordering::Relaxed);
    }
    let mut ok = true;
    for point in points {
        if insert_mount_point(point).is_none() {
            ok = false;
            break;
        }
    }
    SATURATED.store(!ok, Ordering::Release);
    POLICY_OPEN.store(never_denies, Ordering::Release);
    HAS_MOUNTS.store(!points.is_empty(), Ordering::Release);
    ALL_READ_ONLY.store(all_read_only, Ordering::Release);
    SEQ.store(seq.wrapping_add(2), Ordering::Release);
}

/// The current generation (one acquire load): the memo's invalidation
/// key.
fn generation() -> u64 {
    SEQ.load(Ordering::Acquire) / 2
}

// ---------------------------------------------------------------------
// The probe (lock-free, allocation-free)
// ---------------------------------------------------------------------

/// One hash-set lookup (linear probing, bounded).
fn contains(hashed: u64) -> bool {
    let h = key(hashed);
    let mut idx = (h as usize) & (SLOTS - 1);
    for _ in 0..SLOTS {
        let cur = HASHES[idx].load(Ordering::Relaxed);
        if cur == 0 {
            return false;
        }
        if cur == h {
            return true;
        }
        idx = (idx + 1) & (SLOTS - 1);
    }
    false
}

/// Walk `path`'s components against the published set (see the module
/// docs). `None` = the spelling is not one the filter reasons about.
fn probe(path: &str) -> Option<Verdict> {
    let bytes = path.as_bytes();
    if bytes.first() != Some(&b'/') {
        return None; // relative or a bare drive spelling
    }
    if bytes.len() > 1 && bytes[bytes.len() - 1] == b'/' {
        // A trailing slash normalizes away, and the normalized spelling's
        // boundary-ancestor answer is the engine's (a mount below the
        // point): not a spelling the walk reasons about.
        return None;
    }
    // The root prefix `/` (the path's own first prefix, and itself the
    // path when it is `/`).
    let mut h = fnv_byte(MOUNT_SEED, b'/');
    if contains(h) {
        return Some(Verdict::Slow);
    }
    let mut i = 1;
    while i < bytes.len() {
        let mut j = i;
        while j < bytes.len() && bytes[j] != b'/' {
            j += 1;
        }
        if j == i {
            return None; // an empty component: `//` or a trailing `/`
        }
        let comp = &bytes[i..j];
        if comp == b"." || comp == b".." {
            return None;
        }
        // A dlmap-cache spelling names our own materialized tree and is
        // the engine's business (spec 07 §8 / tebako#502): never the
        // host fast path.
        if crate::context::is_dlmap_component(component(comp)) {
            return None;
        }
        for &b in comp {
            h = fnv_byte(h, b);
        }
        if contains(h) {
            return Some(Verdict::Slow);
        }
        if j < bytes.len() {
            h = fnv_byte(h, b'/');
            i = j + 1;
        } else {
            i = j;
        }
    }
    // The path itself as a boundary ancestor of some mount point.
    if contains(fnv_bytes(ANCESTOR_SEED, bytes)) {
        return Some(Verdict::Slow);
    }
    Some(Verdict::Outside)
}

fn component(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap_or("")
}

/// The published verdict for one path: `Outside` only when the mount
/// table provably holds nothing at or below it AND the bound policy
/// provably allows the host fall-through.
pub fn classify(path: &str) -> Verdict {
    for _ in 0..4 {
        let s1 = SEQ.load(Ordering::Acquire);
        if s1 & 1 == 1 {
            std::hint::spin_loop();
            continue;
        }
        if SATURATED.load(Ordering::Relaxed) || !POLICY_OPEN.load(Ordering::Relaxed) {
            return Verdict::Slow;
        }
        let verdict = probe(path).unwrap_or(Verdict::Slow);
        if SEQ.load(Ordering::Acquire) == s1 {
            return verdict;
        }
    }
    Verdict::Slow
}

// ---------------------------------------------------------------------
// The verdict memo (per-thread, generation-keyed)
// ---------------------------------------------------------------------

struct MemoSlot {
    generation: u64,
    hash: u64,
    path: String,
}

thread_local! {
    static MEMO: std::cell::RefCell<Vec<Option<MemoSlot>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

fn memo_hit(generation: u64, path: &str) -> bool {
    let hash = fnv_bytes(MEMO_SEED, path.as_bytes());
    let idx = (hash as usize) & (MEMO_SLOTS - 1);
    // try_with, never with: the interposed file calls run during process
    // teardown too (glibc's exit handlers flush stdio and call back into
    // the shim AFTER the thread-local destructors have run); a destroyed
    // memo is a memo miss, never a panic in an exit handler
    // (tamatebako/tebako#1500).
    MEMO.try_with(|memo| {
        let memo = memo.borrow();
        match memo.get(idx) {
            Some(Some(slot)) => {
                slot.generation == generation && slot.hash == hash && slot.path == path
            }
            _ => false,
        }
    })
    .unwrap_or(false)
}

/// Record that the ENGINE answered the host passthrough for `path` (the
/// shim's routing layer calls this on every `PathRoute::Host`). The
/// entry is valid only for the published generation and only while every
/// mount is read-only — a COW overlay's write can change what a mount
/// holds under a fixed mount table.
pub fn note_host(path: &str) {
    let generation = generation();
    if !ALL_READ_ONLY.load(Ordering::Relaxed) || !POLICY_OPEN.load(Ordering::Relaxed) {
        return;
    }
    let hash = fnv_bytes(MEMO_SEED, path.as_bytes());
    let idx = (hash as usize) & (MEMO_SLOTS - 1);
    // try_with: a call landing after the thread-local destructor ran (an
    // exit handler's interposed call) is a no-op — never a panic
    // (tamatebako/tebako#1500).
    let _ = MEMO.try_with(|memo| {
        let mut memo = memo.borrow_mut();
        if memo.is_empty() {
            memo.resize_with(MEMO_SLOTS, || None);
        }
        let slot = &mut memo[idx];
        match slot {
            Some(existing)
                if existing.generation == generation
                    && existing.hash == hash
                    && existing.path == path => {}
            _ => {
                *slot = Some(MemoSlot {
                    generation,
                    hash,
                    path: path.to_string(),
                });
            }
        }
    });
}

/// The host-passthrough decision for one path: the published filter or
/// the memoized engine verdict, both of them `Outside`-only.
fn host_path(path: &str) -> bool {
    let generation = generation();
    if memo_hit(generation, path) {
        return true;
    }
    classify(path) == Verdict::Outside
}

// ---------------------------------------------------------------------
// The fast-path answers (one per engine surface the shim routes)
// ---------------------------------------------------------------------

/// The host-passthrough answer for a stat-class call (stat/lstat/statx),
/// emitting the engine's own `stat` event and counter when armed.
/// `true` = the caller answers `Host` without the context lock.
pub fn host_stat(path: &str) -> bool {
    if !host_path(path) {
        return false;
    }
    crate::metrics::record_stat();
    if let Some(start) = trace::Start::now() {
        let event = trace::Event::new(trace::Op::Stat, path, "host");
        let event = if HAS_MOUNTS.load(Ordering::Relaxed) {
            event
        } else {
            event.detail("reason", Value::String("no-mounts".to_string()))
        };
        trace::emit(event.dur(start));
    }
    true
}

/// The host-passthrough answer for an open-class call. `read_only` is
/// the caller's normalized flag class (the `need` the engine's event
/// carries).
pub fn host_open(path: &str, read_only: bool) -> bool {
    if !host_path(path) {
        return false;
    }
    crate::metrics::record_open();
    if let Some(start) = trace::Start::now() {
        let event = trace::Event::new(trace::Op::Open, path, "host");
        let event = if HAS_MOUNTS.load(Ordering::Relaxed) {
            let need = if read_only {
                HostAccess::Ro
            } else {
                HostAccess::Rw
            };
            event.detail(
                "need",
                Value::String(crate::context::need_token(need).to_string()),
            )
        } else {
            event.detail("reason", Value::String("no-mounts".to_string()))
        };
        trace::emit(event.dur(start));
    }
    true
}

/// The host-passthrough answer for a path call the engine answers
/// without an event of its own (access, readlink, opendir, the write
/// gate): the filter's verdict alone.
pub fn host_path_call(path: &str) -> bool {
    host_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every test republishes what it needs; the global filter is
    /// process state, so the crate's context lock serializes them like
    /// the engine tests.
    fn publish_points(points: &[&str], never_denies: bool) {
        publish(points, never_denies, true);
    }

    #[test]
    fn a_path_under_a_mount_is_slow_and_outside_one_is_outside() {
        let _lock = crate::context::lock_global_context();
        publish_points(&["/__tfs__", "/app"], true);
        assert_eq!(classify("/__tfs__"), Verdict::Slow);
        assert_eq!(
            classify("/__tfs__/lib/ruby/3.3.0/rubygems.rb"),
            Verdict::Slow
        );
        assert_eq!(classify("/app"), Verdict::Slow);
        // The boundary ancestors answer Slow (the synthesized-directory
        // case), including the root.
        assert_eq!(classify("/"), Verdict::Slow);
        assert_eq!(classify("/app"), Verdict::Slow);
        // A host path outside every mount.
        assert_eq!(classify("/etc/hosts"), Verdict::Outside);
        assert_eq!(classify("/usr/lib/libz.dylib"), Verdict::Outside);
        assert_eq!(classify("/__tfs_other/x"), Verdict::Outside);
        publish_points(&[], true);
        assert_eq!(classify("/__tfs__/x"), Verdict::Outside);
        assert_eq!(classify("/"), Verdict::Outside);
    }

    #[test]
    fn a_deep_mount_point_makes_every_ancestor_slow() {
        let _lock = crate::context::lock_global_context();
        publish_points(&["/a/b/c"], true);
        for path in ["/", "/a", "/a/b", "/a/b/c", "/a/b/c/d", "/a/b/c/"] {
            assert_eq!(classify(path), Verdict::Slow, "{path}");
        }
        for path in ["/a/b/cd", "/a/bb", "/ab", "/x"] {
            assert_eq!(classify(path), Verdict::Outside, "{path}");
        }
    }

    #[test]
    fn a_jailed_policy_never_answers_outside() {
        let _lock = crate::context::lock_global_context();
        publish_points(&["/__tfs__"], false);
        assert_eq!(classify("/etc/hosts"), Verdict::Slow);
        publish_points(&["/__tfs__"], true);
        assert_eq!(classify("/etc/hosts"), Verdict::Outside);
    }

    #[test]
    fn spellings_the_filter_does_not_reason_about_are_slow() {
        let _lock = crate::context::lock_global_context();
        publish_points(&["/__tfs__"], true);
        for path in [
            "",
            "relative/path",
            "/etc//hosts",
            "/etc/",
            "/etc/./hosts",
            "/etc/../hosts",
            "A:/t/x",
            "/tmp/tebako-dl-abc123/__tfs__/x",
            "/tmp/tebako-dlcache/key/__tfs__/x",
        ] {
            assert_eq!(classify(path), Verdict::Slow, "{path}");
        }
    }

    #[test]
    fn an_oversized_mount_table_saturates_to_slow() {
        let _lock = crate::context::lock_global_context();
        let deep = format!("/{}", vec!["d"; 16].join("/x/"));
        let points: Vec<String> = (0..8).map(|i| format!("/m{i}")).collect();
        let refs: Vec<&str> = points.iter().map(String::as_str).collect();
        publish_points(&refs, true);
        assert_eq!(classify("/etc/hosts"), Verdict::Outside);
        publish_points(&[deep.as_str()], true);
        assert_eq!(classify("/etc/hosts"), Verdict::Outside);
        // A mount point the filter cannot spell (a bare drive) saturates
        // the whole filter: every probe is the engine's.
        publish_points(&["A:/t"], true);
        assert_eq!(classify("/etc/hosts"), Verdict::Slow);
        publish_points(&["/__tfs__"], true);
        assert_eq!(classify("/etc/hosts"), Verdict::Outside);
    }

    #[test]
    fn the_memo_answers_inside_a_root_mount_and_dies_with_the_generation() {
        let _lock = crate::context::lock_global_context();
        // A mount at `/` covers every absolute path: the filter cannot
        // clear anything, and the memo carries the engine's own answer.
        publish_points(&["/"], true);
        assert_eq!(classify("/etc/hosts"), Verdict::Slow);
        assert!(!host_path("/etc/hosts"));
        note_host("/etc/hosts");
        assert!(host_path("/etc/hosts"));
        assert!(!host_path("/etc/passwd"));
        // The mount table moved: the old verdict is gone.
        publish_points(&["/"], true);
        assert!(!host_path("/etc/hosts"));
    }
}
