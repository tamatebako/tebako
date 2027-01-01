//! The decompressed-block cache (spec 20 §9; tebako#1442).
//!
//! Every read of a slab-backed limnifs drop pays a decompression, and
//! every process on the machine pays it again: the limnifs-core drop and
//! frame caches are per-process and invisible to the next boot, to a
//! sibling process on the same runtime, or to a second shim invocation.
//! This module is the machine-wide answer — a content-addressed cache of
//! **decompressed blocks** keyed by `(image digest, block index)`:
//!
//! - **Block.** A fixed plaintext grid over each drop's decompressed
//!   bytes: [`BLOCK_BYTES`] (256 KiB — the limnifs seekable container's
//!   frame size, so a block never spans more frames than the window it
//!   serves and tebako#464's bounded-window rule holds). A drop smaller
//!   than one block is a single block, so a small-drop image (the tebako
//!   writer's usual shape) caches whole drops.
//! - **Image digest.** The image's own content identity — for a limnifs
//!   image the manifest's `metadata_reference` hash (BLAKE3 over the
//!   inline metadata blob), already verified at mount-open, so the
//!   namespace costs nothing to compute. Block indices are the dense
//!   enumeration of the image's blocks in slab/record order, so two
//!   processes opening the same image compute the same key for the same
//!   block (spec 20 §9's determinism rule).
//! - **Storage.** ONE fixed-geometry slot table per image, held in a
//!   mapping: a **writable shared region** (POSIX `shm_open`, Windows a
//!   named section) when sharing is available, else **anonymous mmap**
//!   memory. Never both — `TEBAKO_BLOCK_CACHE_MAX` therefore bounds the
//!   cache's resident bytes once, not per tier. Eviction is an
//!   in-process LRU over the slot table (a strict LRU on the anonymous
//!   fallback; on the shared region the victim is claimed with a
//!   compare-and-swap, so a peer's slot is never overwritten under it).
//! - **Optional disk tier.** `TEBAKO_BLOCK_CACHE_DISK=1` adds a cold
//!   tier under `<tebako home>/cache/blocks` (the platform default
//!   `~/.tebako`, spec 05 §3), one file per block keyed the same way,
//!   written atomically (tmp + rename) and bounded by
//!   `TEBAKO_BLOCK_CACHE_DISK_MAX`.
//! - **Zero-copy reads.** A cache hit serves the requested window as a
//!   slice of the resident block — one copy straight into the caller's
//!   buffer, no per-read allocation and no decode. A miss decodes once,
//!   in place, into the slot's payload.
//!
//! ## Correctness never depends on the cache
//!
//! A cached block is trusted only while its BLAKE3 digest matches the
//! record written with it: the digest is computed at fill time and
//! re-verified on every read of a region another process can write (the
//! shared region) and of the disk tier. A block that fails is rejected —
//! counted, traced, its slot emptied — and re-decompressed. A fresh
//! decode that disagrees with the image's own content digest (a
//! whole-drop block hashes to its drop id) is served uncached, never
//! cached. Every failure of the cache — no mapping (WASI), a geometry a
//! peer sized differently, a corrupt slot, a full disk, a permission
//! error — degrades to the caller's direct decode: the cache can be
//! wrong about nothing, because it only ever holds plaintext the image
//! already commits to.
//!
//! ## Configuration (`TEBAKO_BLOCK_CACHE_*`)
//!
//! | variable | meaning | default |
//! |----------|---------|---------|
//! | `TEBAKO_BLOCK_CACHE_MAX` | byte budget per image (`64M`, `4096`, `1G`); `0` disables the cache | `64M` |
//! | `TEBAKO_BLOCK_CACHE_SHARED` | `1`/`0`: prefer the machine-wide shared region | `1` |
//! | `TEBAKO_BLOCK_CACHE_DISK` | `1`/`0`: enable the on-disk tier | `0` |
//! | `TEBAKO_BLOCK_CACHE_DIR` | the disk tier's root (overrides `<tebako home>/cache/blocks`) | unset |
//! | `TEBAKO_BLOCK_CACHE_DISK_MAX` | the disk tier's byte budget | `256M` |
//!
//! A malformed value is never an error: the variable is ignored with a
//! `TEBAKO_DEBUG` warning and the default stands (the cache is not
//! correctness-bearing, so it never gates a run). Builds under
//! `cfg(test)` default `shared` OFF unless the variable is set — the
//! test seam that keeps the suite from littering the machine's shared
//! memory; the cross-process tests opt in explicitly.
//!
//! ## Counters (spec 25, spec 40)
//!
//! [`Counters`] counts hits by tier, misses, decoded blocks and bytes,
//! decoded time, served bytes, digest rejections and evictions. They
//! surface on the trace bus as `blockcache` events (`config` at a
//! mount-open, `reject` on a digest failure, `summary` from
//! [`emit_trace_summary`]) and on the audit journal as one `block-cache`
//! line ([`journal_summary`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::trace;

/// The block granularity: 256 KiB of drop plaintext — the limnifs
/// seekable container's frame size, so a block never spans more frames
/// than the read window that touches it (spec 20 §9).
pub const BLOCK_BYTES: usize = 256 * 1024;

/// The block cache's byte budget per image.
pub const ENV_MAX: &str = "TEBAKO_BLOCK_CACHE_MAX";
/// Whether the machine-wide shared region is preferred.
pub const ENV_SHARED: &str = "TEBAKO_BLOCK_CACHE_SHARED";
/// Whether the optional on-disk tier is enabled.
pub const ENV_DISK: &str = "TEBAKO_BLOCK_CACHE_DISK";
/// The on-disk tier's root (overrides the store's `cache/blocks`).
pub const ENV_DIR: &str = "TEBAKO_BLOCK_CACHE_DIR";
/// The on-disk tier's byte budget.
pub const ENV_DISK_MAX: &str = "TEBAKO_BLOCK_CACHE_DISK_MAX";

/// The default per-image byte budget: the limnifs-core drop cache's own
/// default (64 MiB), so the block cache is never the larger of the two.
pub const DEFAULT_MAX_BYTES: usize = 64 * 1024 * 1024;
/// The default on-disk tier budget.
pub const DEFAULT_DISK_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// The slot ceiling: a pathological `TEBAKO_BLOCK_CACHE_MAX` (a gigabyte
/// with tiny blocks) must not turn the descriptor table into the
/// allocation the budget was meant to bound.
pub const MAX_SLOTS: usize = 1 << 17;

/// The region's page-aligned header.
const HEADER_LEN: usize = 4096;
/// One slot descriptor.
const DESC_LEN: usize = 64;
/// The region identity: "TBKBLK01" little-endian (the layout version is
/// the last two bytes).
const REGION_MAGIC: u64 = u64::from_le_bytes(*b"TBKBLK01");
const REGION_VERSION: u32 = 1;

/// The on-disk tier's file header.
const DISK_HEADER_LEN: usize = 64;
const DISK_MAGIC: [u8; 8] = *b"TBKBLKD1";

const EMPTY: u32 = 0;
const WRITING: u32 = 1;
const READY: u32 = 2;

/// The content address of one decompressed block (spec 20 §9): the
/// image's identity digest — a limnifs image's `metadata_reference`
/// hash — and the block's dense index within that image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockKey {
    /// The image digest (32 bytes: BLAKE3 of the image's metadata blob).
    pub image: [u8; 32],
    /// The block's index within the image.
    pub index: u32,
}

/// The cache's configured shape, resolved from the environment once per
/// process ([`Config::from_env`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Bytes of decompressed plaintext the cache may hold per image;
    /// `0` disables the cache.
    pub max_bytes: usize,
    /// Prefer the machine-wide shared region (POSIX `shm_open` / the
    /// Windows named section).
    pub shared: bool,
    /// The on-disk tier's root; `None` = no disk tier.
    pub disk: Option<PathBuf>,
    /// The on-disk tier's byte budget.
    pub disk_max_bytes: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            max_bytes: DEFAULT_MAX_BYTES,
            shared: !cfg!(test),
            disk: None,
            disk_max_bytes: DEFAULT_DISK_MAX_BYTES,
        }
    }
}

impl Config {
    /// Resolve the configuration from the process environment. A
    /// malformed value is ignored with a warning — the default stands
    /// (the cache never gates a run).
    pub fn from_env() -> Config {
        Config::from_lookup(|k| std::env::var(k).ok())
    }

    /// [`Config::from_env`] over an injectable lookup (the tests' seam:
    /// no test mutates the process environment).
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Config {
        let mut config = Config::default();
        if let Some(raw) = lookup(ENV_MAX).filter(|v| !v.is_empty()) {
            match parse_bytes(&raw) {
                Some(n) => config.max_bytes = usize::try_from(n).unwrap_or(usize::MAX),
                None => warn_bad_value(ENV_MAX, &raw),
            }
        }
        if let Some(raw) = lookup(ENV_SHARED).filter(|v| !v.is_empty()) {
            match parse_flag(&raw) {
                Some(f) => config.shared = f,
                None => warn_bad_value(ENV_SHARED, &raw),
            }
        }
        match lookup(ENV_DISK).filter(|v| !v.is_empty()) {
            Some(raw) => match parse_flag(&raw) {
                Some(true) => config.disk = disk_root(&lookup),
                Some(false) => config.disk = None,
                None => warn_bad_value(ENV_DISK, &raw),
            },
            // Naming the directory is itself the opt-in.
            None => {
                if lookup(ENV_DIR).filter(|v| !v.is_empty()).is_some() {
                    config.disk = disk_root(&lookup);
                }
            }
        }
        if let Some(raw) = lookup(ENV_DISK_MAX).filter(|v| !v.is_empty()) {
            match parse_bytes(&raw) {
                Some(n) => config.disk_max_bytes = n,
                None => warn_bad_value(ENV_DISK_MAX, &raw),
            }
        }
        config
    }

    /// Whether the cache can hold anything at all.
    pub fn enabled(&self) -> bool {
        self.max_bytes > 0
    }
}

/// The disk tier's root: `$TEBAKO_BLOCK_CACHE_DIR`, else the tebako
/// home's `cache/blocks` (spec 05 §3's store layout; `cache/` is the
/// cache's own namespace). The home resolves through the same lookup
/// the rest of the configuration took (the store's one home rule).
fn disk_root(lookup: &impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    if let Some(dir) = lookup(ENV_DIR).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    tpkg::runtime_store::tebako_home(|k| lookup(k))
        .ok()
        .map(|home| disk_tier_root(&home))
}

/// The disk tier's root under a tebako home.
pub fn disk_tier_root(home: &Path) -> PathBuf {
    home.join("cache").join("blocks")
}

fn warn_bad_value(name: &str, raw: &str) {
    tebako_log::log!(
        tebako_log::Level::Warn,
        "tfs",
        "block cache: ignoring malformed {name}={raw:?} (the default stands)"
    );
}

/// Parse a byte count: bare digits, or a `K`/`M`/`G` suffix (optionally
/// followed by `B`/`iB`). `"64M"` = 64 MiB.
pub fn parse_bytes(raw: &str) -> Option<u64> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    let split = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (digits, suffix) = text.split_at(split);
    let value: u64 = digits.parse().ok()?;
    let multiplier: u64 = match suffix.trim().to_ascii_uppercase().as_str() {
        "" | "B" => 1,
        "K" | "KB" | "KIB" => 1 << 10,
        "M" | "MB" | "MIB" => 1 << 20,
        "G" | "GB" | "GIB" => 1 << 30,
        _ => return None,
    };
    value.checked_mul(multiplier)
}

/// Parse a boolean flag (`1|true|yes|on` / `0|false|no|off`,
/// case-insensitive) — the store convention's spelling.
fn parse_flag(raw: &str) -> Option<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// The cache's counters (spec 25's observability; journaled per
/// [`journal_summary`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Reads served from any tier.
    pub hits: u64,
    /// Hits served from the in-process (anonymous) mapping.
    pub hits_memory: u64,
    /// Hits served from a shared region.
    pub hits_shared: u64,
    /// Hits served from the on-disk tier.
    pub hits_disk: u64,
    /// Reads that needed a decode.
    pub misses: u64,
    /// Blocks decoded.
    pub decompressed: u64,
    /// Plaintext bytes decoded.
    pub decompressed_bytes: u64,
    /// Nanoseconds spent inside the decoders.
    pub decompress_nanos: u64,
    /// Bytes handed to callers.
    pub served_bytes: u64,
    /// Cached blocks rejected by digest and re-decoded.
    pub rejected: u64,
    /// Blocks evicted (LRU or disk pruning).
    pub evictions: u64,
}

#[derive(Default)]
struct AtomicCounters {
    hits: AtomicU64,
    hits_memory: AtomicU64,
    hits_shared: AtomicU64,
    hits_disk: AtomicU64,
    misses: AtomicU64,
    decompressed: AtomicU64,
    decompressed_bytes: AtomicU64,
    decompress_nanos: AtomicU64,
    served_bytes: AtomicU64,
    rejected: AtomicU64,
    evictions: AtomicU64,
}

impl AtomicCounters {
    fn add(counter: &AtomicU64, n: u64) {
        counter.fetch_add(n, Ordering::Relaxed);
    }

    fn snapshot(&self) -> Counters {
        let get = |c: &AtomicU64| c.load(Ordering::Relaxed);
        Counters {
            hits: get(&self.hits),
            hits_memory: get(&self.hits_memory),
            hits_shared: get(&self.hits_shared),
            hits_disk: get(&self.hits_disk),
            misses: get(&self.misses),
            decompressed: get(&self.decompressed),
            decompressed_bytes: get(&self.decompressed_bytes),
            decompress_nanos: get(&self.decompress_nanos),
            served_bytes: get(&self.served_bytes),
            rejected: get(&self.rejected),
            evictions: get(&self.evictions),
        }
    }
}

// ---------------------------------------------------------------------
// The mapping: the module's one FFI boundary (spec 14's unsafe rule).
// ---------------------------------------------------------------------

mod mem {
    //! The two mappings the cache needs: anonymous memory and a named
    //! shared region. Every `unsafe` in the block cache lives here.

    /// A fixed-length readable/writable mapping.
    pub struct Mapping {
        ptr: *mut u8,
        len: usize,
        private: bool,
    }

    // SAFETY: the mapping's address and length never change for its
    // lifetime; concurrent access is governed by the slot-state protocol
    // (release/acquire atomics) or by the owning mutex.
    unsafe impl Send for Mapping {}
    // SAFETY: as above — shared access is limited to the atomics and the
    // slot payloads, whose exclusivity the state protocol establishes.
    unsafe impl Sync for Mapping {}

    impl Mapping {
        /// The bytes `[off, off + len)` of the mapping.
        ///
        /// # Panics
        /// When the range is outside the mapping (a caller bug: every
        /// caller offsets from the validated geometry).
        pub fn bytes(&self, off: usize, len: usize) -> &[u8] {
            assert!(off + len <= self.len, "block cache mapping range");
            // SAFETY: the range is inside the mapping, which outlives
            // the borrow.
            unsafe { std::slice::from_raw_parts(self.ptr.add(off), len) }
        }

        /// Run `f` over the mutable bytes `[off, off + len)` of the
        /// mapping. The caller owns the slot (claimed in state
        /// `WRITING`) for the duration of the call and no other borrow
        /// of the slot is alive; the closure shape keeps the
        /// shared-mutation proof inside this FFI boundary.
        ///
        /// # Panics
        /// When the range is outside the mapping.
        pub fn with_bytes_mut<R>(
            &self,
            off: usize,
            len: usize,
            f: impl FnOnce(&mut [u8]) -> R,
        ) -> R {
            assert!(off + len <= self.len, "block cache mapping range");
            // SAFETY: as `bytes`; exclusivity is the slot protocol's
            // (one writer per slot, claimed by compare-and-swap).
            f(unsafe { std::slice::from_raw_parts_mut(self.ptr.add(off), len) })
        }
    }

    #[cfg(all(unix, not(target_os = "wasi")))]
    mod posix {
        use super::Mapping;
        use std::ffi::CString;

        #[cfg(any(target_os = "linux", target_os = "android"))]
        const ANON_FLAG: libc::c_int = libc::MAP_ANONYMOUS;
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        const ANON_FLAG: libc::c_int = libc::MAP_ANON;

        pub fn anon(len: usize) -> Option<Mapping> {
            // SAFETY: an anonymous mapping with no file backing; the
            // MAP_FAILED sentinel is checked.
            let ptr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | ANON_FLAG,
                    -1,
                    0,
                )
            };
            if ptr == libc::MAP_FAILED {
                return None;
            }
            Some(Mapping {
                ptr: ptr.cast(),
                len,
                private: true,
            })
        }

        pub fn shared(name: &str, len: usize) -> Option<Mapping> {
            let cname = CString::new(name).ok()?;
            // SAFETY: `cname` is a valid NUL-terminated string.
            let fd = unsafe {
                libc::shm_open(
                    cname.as_ptr(),
                    libc::O_RDWR | libc::O_CREAT | libc::O_CLOEXEC,
                    0o600,
                )
            };
            if fd < 0 {
                return None;
            }
            // SAFETY: a zeroed `stat` is a valid out-parameter for fstat.
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstat(fd, &mut st) } != 0 {
                // SAFETY: `fd` is open on this path.
                unsafe { libc::close(fd) };
                return None;
            }
            let size = usize::try_from(st.st_size).unwrap_or(0);
            if size == 0 {
                // A fresh object: size it. A concurrent creator may beat
                // us to the same (identical) size — harmless.
                if unsafe { libc::ftruncate(fd, len as libc::off_t) } != 0 {
                    unsafe { libc::close(fd) };
                    return None;
                }
            } else if size < len {
                // A peer sized the object smaller than our geometry: no
                // sharing (the caller falls back to anonymous memory).
                unsafe { libc::close(fd) };
                return None;
            }
            // SAFETY: `fd` is an open shared-memory descriptor sized at
            // least `len`; the mapping is read/write and shared.
            let ptr = unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    fd,
                    0,
                )
            };
            unsafe { libc::close(fd) };
            if ptr == libc::MAP_FAILED {
                return None;
            }
            Some(Mapping {
                ptr: ptr.cast(),
                len,
                private: false,
            })
        }

        pub fn unmap(mapping: &Mapping) {
            // SAFETY: the mapping came from mmap with this pointer/length.
            unsafe { libc::munmap(mapping.ptr.cast(), mapping.len) };
        }

        /// Remove a named region (the tests' cleanup; a shipped
        /// process leaves the region for the next process to attach).
        #[cfg(test)]
        pub fn unlink_shared(name: &str) {
            if let Ok(cname) = CString::new(name) {
                // SAFETY: `cname` is a valid NUL-terminated string.
                unsafe { libc::shm_unlink(cname.as_ptr()) };
            }
        }

        pub fn discard(mapping: &Mapping, off: usize, len: usize) {
            if !mapping.private || len == 0 {
                return;
            }
            // SAFETY: the range is inside a private anonymous mapping;
            // MADV_DONTNEED returns the pages to the OS (zero-filled on
            // the next touch) — what eviction wants from the resident
            // set's budget.
            unsafe {
                libc::madvise(mapping.ptr.add(off).cast(), len, libc::MADV_DONTNEED);
            }
        }
    }

    #[cfg(windows)]
    mod win {
        use super::Mapping;
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, MapViewOfFile, OpenFileMappingW, UnmapViewOfFile,
            FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READWRITE,
        };

        fn wide(name: &str) -> Vec<u16> {
            name.encode_utf16().chain(std::iter::once(0)).collect()
        }

        fn map(handle: HANDLE, len: usize) -> Option<Mapping> {
            if handle.is_null() {
                return None;
            }
            // SAFETY: `handle` is a section handle; the view's null
            // result is checked and the handle is closed.
            let view = unsafe { MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, len) };
            unsafe { CloseHandle(handle) };
            if view.Value.is_null() {
                return None;
            }
            Some(Mapping {
                ptr: view.Value.cast(),
                len,
                private: false,
            })
        }

        pub fn anon(len: usize) -> Option<Mapping> {
            // SAFETY: an unnamed pagefile-backed section — private to
            // this process (no name to open it by).
            let handle = unsafe {
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    std::ptr::null(),
                    PAGE_READWRITE,
                    (len >> 32) as u32,
                    (len & 0xFFFF_FFFF) as u32,
                    std::ptr::null(),
                )
            };
            let mut mapping = map(handle, len)?;
            mapping.private = true;
            Some(mapping)
        }

        pub fn shared(name: &str, len: usize) -> Option<Mapping> {
            let name = wide(name);
            // SAFETY: `name` is NUL-terminated; an existing section is
            // opened, else created at our geometry.
            let handle = unsafe {
                let existing = OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, name.as_ptr());
                if existing.is_null() {
                    CreateFileMappingW(
                        INVALID_HANDLE_VALUE,
                        std::ptr::null(),
                        PAGE_READWRITE,
                        (len >> 32) as u32,
                        (len & 0xFFFF_FFFF) as u32,
                        name.as_ptr(),
                    )
                } else {
                    existing
                }
            };
            map(handle, len)
        }

        pub fn unmap(mapping: &Mapping) {
            // SAFETY: the view came from MapViewOfFile.
            unsafe {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: mapping.ptr.cast(),
                });
            }
        }

        pub fn discard(_mapping: &Mapping, _off: usize, _len: usize) {}

        #[cfg(test)]
        pub fn unlink_shared(_name: &str) {
            // A named section lives only while a handle or view is open.
        }
    }

    #[cfg(all(unix, not(target_os = "wasi")))]
    use posix as sys;
    #[cfg(windows)]
    use win as sys;
    #[cfg(target_os = "wasi")]
    mod sys {
        use super::Mapping;
        /// WASI has no shared memory and no mmap: the cache is inert
        /// there (spec 20 §9 — an unavailable backing degrades to the
        /// caller's direct decode, never an error).
        pub fn anon(_len: usize) -> Option<Mapping> {
            None
        }
        pub fn shared(_name: &str, _len: usize) -> Option<Mapping> {
            None
        }
        pub fn unmap(_mapping: &Mapping) {}
        pub fn discard(_mapping: &Mapping, _off: usize, _len: usize) {}
        #[cfg(test)]
        pub fn unlink_shared(_name: &str) {}
    }

    impl Mapping {
        /// Anonymous memory of `len` bytes.
        pub fn anon(len: usize) -> Option<Mapping> {
            sys::anon(len)
        }

        /// The named shared region `name`, sized `len` (created when
        /// absent). `None` when the platform refuses or an existing
        /// object is smaller than `len`.
        pub fn shared(name: &str, len: usize) -> Option<Mapping> {
            sys::shared(name, len)
        }

        /// Return the slot's pages to the OS (private mappings only).
        pub fn discard(&self, off: usize, len: usize) {
            sys::discard(self, off, len);
        }

        /// Remove the named shared region `name` (the tests' cleanup;
        /// a process never unlinks a region a peer may still attach to).
        #[cfg(test)]
        pub fn unlink_shared(name: &str) {
            sys::unlink_shared(name);
        }
    }

    impl Drop for Mapping {
        fn drop(&mut self) {
            sys::unmap(self);
        }
    }
}

// ---------------------------------------------------------------------
// The slot table.
// ---------------------------------------------------------------------

/// One slot descriptor, 64 bytes, every field atomic so a peer process's
/// reads and writes are well-defined. The slot protocol (spec 20 §9):
/// `EMPTY → WRITING → READY`; a writer fills the descriptor and the
/// payload before the release store of `READY`, a reader reads the
/// payload only after the acquire load of `READY`, and every transition
/// is claimed by a compare-and-swap.
#[repr(C)]
struct SlotDesc {
    state: AtomicU32,
    len: AtomicU32,
    index: AtomicU32,
    _pad0: AtomicU32,
    generation: AtomicU64,
    digest: [AtomicU64; 4],
    _pad1: AtomicU64,
}

impl SlotDesc {
    fn load_digest(&self, ordering: Ordering) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (i, word) in self.digest.iter().enumerate() {
            out[i * 8..(i + 1) * 8].copy_from_slice(&word.load(ordering).to_le_bytes());
        }
        out
    }

    fn store_digest(&self, digest: &[u8; 32], ordering: Ordering) {
        for (i, word) in self.digest.iter().enumerate() {
            let bytes: [u8; 8] = digest[i * 8..(i + 1) * 8].try_into().unwrap();
            word.store(u64::from_le_bytes(bytes), ordering);
        }
    }
}

/// The region header (page 0). Written once by the creator — the magic
/// last, with a release store, so an attacher that sees it sees the rest.
#[repr(C)]
struct RegionHeader {
    magic: AtomicU64,
    version: AtomicU32,
    slot_size: AtomicU32,
    slot_count: AtomicU32,
    _pad0: AtomicU32,
    image: [AtomicU64; 4],
}

/// The slot geometry: deterministic from the image's block table and the
/// byte budget, so every process opening the same image agrees on it
/// (spec 20 §9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Geometry {
    slot_size: usize,
    slot_count: usize,
}

impl Geometry {
    fn new(max_block_len: usize, max_bytes: usize) -> Geometry {
        let slot_size = align_up(max_block_len.clamp(1, BLOCK_BYTES), DESC_LEN);
        Geometry {
            slot_size,
            slot_count: (max_bytes / slot_size).clamp(1, MAX_SLOTS),
        }
    }

    fn desc_base(&self) -> usize {
        HEADER_LEN
    }

    fn payload_base(&self) -> usize {
        align_up(HEADER_LEN + self.slot_count * DESC_LEN, HEADER_LEN)
    }

    fn region_len(&self) -> usize {
        self.payload_base() + self.slot_count * self.slot_size
    }
}

const fn align_up(value: usize, align: usize) -> usize {
    (value + align - 1) & !(align - 1)
}

/// A fixed-geometry slot table over one mapping.
struct SlotRegion {
    map: mem::Mapping,
    geometry: Geometry,
}

impl SlotRegion {
    /// The shared region for `image`, when `prefer_shared` and the
    /// region is usable — `None` otherwise (the caller falls back to
    /// anonymous memory).
    fn shared(image: &[u8; 32], geometry: Geometry) -> Option<SlotRegion> {
        let map = mem::Mapping::shared(&shared_name(image), geometry.region_len())?;
        SlotRegion::attach(map, image, geometry)
    }

    /// A fresh anonymous region for `image`.
    fn anon(image: &[u8; 32], geometry: Geometry) -> Option<SlotRegion> {
        let map = mem::Mapping::anon(geometry.region_len())?;
        SlotRegion::attach(map, image, geometry)
    }

    fn attach(map: mem::Mapping, image: &[u8; 32], geometry: Geometry) -> Option<SlotRegion> {
        let region = SlotRegion { map, geometry };
        if region.claim_or_init(image) {
            Some(region)
        } else {
            None
        }
    }

    /// Validate an existing header (a region a peer created) or
    /// initialise a fresh one (magic zero). False when the header
    /// describes a different geometry or image — the region is then not
    /// used at all (never clobbered).
    fn claim_or_init(&self, image: &[u8; 32]) -> bool {
        let header = self.header();
        let magic = header.magic.load(Ordering::Acquire);
        if magic == REGION_MAGIC {
            if header.version.load(Ordering::Acquire) != REGION_VERSION {
                return false;
            }
            if header.slot_size.load(Ordering::Acquire) as usize != self.geometry.slot_size
                || header.slot_count.load(Ordering::Acquire) as usize != self.geometry.slot_count
            {
                return false;
            }
            let mut digest = [0u8; 32];
            for (i, word) in header.image.iter().enumerate() {
                digest[i * 8..(i + 1) * 8]
                    .copy_from_slice(&word.load(Ordering::Acquire).to_le_bytes());
            }
            return &digest == image;
        }
        if magic != 0 {
            return false;
        }
        header.version.store(REGION_VERSION, Ordering::Relaxed);
        header
            .slot_size
            .store(self.geometry.slot_size as u32, Ordering::Relaxed);
        header
            .slot_count
            .store(self.geometry.slot_count as u32, Ordering::Relaxed);
        for (i, word) in header.image.iter().enumerate() {
            let bytes: [u8; 8] = image[i * 8..(i + 1) * 8].try_into().unwrap();
            word.store(u64::from_le_bytes(bytes), Ordering::Relaxed);
        }
        header.magic.store(REGION_MAGIC, Ordering::Release);
        true
    }

    fn header(&self) -> &RegionHeader {
        let base = self.map.bytes(0, HEADER_LEN);
        // SAFETY: the mapping is page-aligned (mmap), HEADER_LEN is a
        // multiple of the header's alignment, and the header is repr(C)
        // of atomics — a valid `RegionHeader` view.
        unsafe { &*base.as_ptr().cast::<RegionHeader>() }
    }

    fn desc(&self, slot: usize) -> &SlotDesc {
        debug_assert!(slot < self.geometry.slot_count);
        let off = self.geometry.desc_base() + slot * DESC_LEN;
        let bytes = self.map.bytes(off, DESC_LEN);
        // SAFETY: `off` is DESC_LEN-aligned within the mapping and the
        // descriptor is repr(C) of atomics.
        unsafe { &*bytes.as_ptr().cast::<SlotDesc>() }
    }

    fn payload_range(&self, slot: usize) -> (usize, usize) {
        let off = self.geometry.payload_base() + slot * self.geometry.slot_size;
        (off, self.geometry.slot_size)
    }

    fn payload(&self, slot: usize, len: usize) -> &[u8] {
        let (off, size) = self.payload_range(slot);
        self.map.bytes(off, len.min(size))
    }

    fn with_payload_mut<R>(&self, slot: usize, len: usize, f: impl FnOnce(&mut [u8]) -> R) -> R {
        let (off, size) = self.payload_range(slot);
        self.map.with_bytes_mut(off, len.min(size), f)
    }

    fn discard_slot(&self, slot: usize) {
        let (off, size) = self.payload_range(slot);
        self.map.discard(off, size);
    }
}

/// The shared region's name for an image: short enough for every
/// platform's limit (macOS caps `shm_open` names at 31 bytes) and
/// carrying the image digest's first 8 bytes — the header carries the
/// full digest, so a name collision costs sharing, never correctness.
fn shared_name(image: &[u8; 32]) -> String {
    let mut name = String::with_capacity(18);
    name.push_str(if cfg!(windows) { "Local\\tb" } else { "/tb" });
    name.push_str(&hex_prefix(image));
    name
}

// ---------------------------------------------------------------------
// The in-process LRU.
// ---------------------------------------------------------------------

const NO_SLOT: u32 = u32::MAX;

/// A doubly-linked LRU list over slot ids (the head is most recently
/// used, the tail the eviction candidate).
struct Lru {
    prev: Vec<u32>,
    next: Vec<u32>,
    head: u32,
    tail: u32,
}

impl Lru {
    fn new(slots: usize) -> Lru {
        Lru {
            prev: vec![NO_SLOT; slots],
            next: vec![NO_SLOT; slots],
            head: NO_SLOT,
            tail: NO_SLOT,
        }
    }

    fn is_linked(&self, slot: u32) -> bool {
        self.head == slot
            || self.tail == slot
            || self.prev[slot as usize] != NO_SLOT
            || self.next[slot as usize] != NO_SLOT
    }

    /// Move `slot` to the head (most recently used), linking it when it
    /// is not in the list yet.
    fn touch(&mut self, slot: u32) {
        if self.head == slot {
            return;
        }
        if self.is_linked(slot) {
            self.unlink(slot);
        }
        self.prev[slot as usize] = NO_SLOT;
        self.next[slot as usize] = self.head;
        if self.head != NO_SLOT {
            self.prev[self.head as usize] = slot;
        }
        self.head = slot;
        if self.tail == NO_SLOT {
            self.tail = slot;
        }
    }

    fn unlink(&mut self, slot: u32) {
        if !self.is_linked(slot) {
            return;
        }
        let (prev, next) = (self.prev[slot as usize], self.next[slot as usize]);
        if prev != NO_SLOT {
            self.next[prev as usize] = next;
        } else if self.head == slot {
            self.head = next;
        }
        if next != NO_SLOT {
            self.prev[next as usize] = prev;
        } else if self.tail == slot {
            self.tail = prev;
        }
        self.prev[slot as usize] = NO_SLOT;
        self.next[slot as usize] = NO_SLOT;
    }

    /// The least recently used slot, still linked.
    fn peek_back(&self) -> Option<u32> {
        (self.tail != NO_SLOT).then_some(self.tail)
    }
}

/// The in-process bookkeeping over the slot table.
struct Index {
    /// Block index → the slot that holds it.
    slots: HashMap<u32, u32>,
    lru: Lru,
    free: Vec<u32>,
    /// Block indices a thread of this process is decoding right now.
    in_flight: Vec<u32>,
}

impl Index {
    fn new(geometry: &Geometry) -> Index {
        Index {
            slots: HashMap::new(),
            lru: Lru::new(geometry.slot_count),
            free: (0..geometry.slot_count as u32).rev().collect(),
            in_flight: Vec::new(),
        }
    }

    fn detach(&mut self, slot: u32) {
        self.lru.unlink(slot);
    }

    fn release_free(&mut self, slot: u32) {
        if !self.free.contains(&slot) {
            self.free.push(slot);
        }
    }
}

// ---------------------------------------------------------------------
// The block table.
// ---------------------------------------------------------------------

/// Where one block lives in the image: its drop and its byte range in
/// that drop's plaintext.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct BlockLoc {
    drop_off: u32,
    len: usize,
}

/// One drop in the block table.
#[derive(Clone, Copy, Debug)]
struct DropEntry {
    digest: [u8; 32],
    len: u32,
    first_block: u32,
}

/// An image's decompressed-block table (spec 20 §9): the dense block
/// enumeration derived from the image's own drop records. Two processes
/// opening the same image build the same table, so `(image digest,
/// block index)` names the same plaintext everywhere.
#[derive(Clone, Debug)]
pub struct BlockTable {
    image: [u8; 32],
    drops: Vec<DropEntry>,
    blocks: Vec<BlockLoc>,
    by_digest: HashMap<[u8; 32], u32>,
    max_block_len: usize,
}

impl BlockTable {
    /// Build the table from an image's drop list — `(drop digest,
    /// plaintext length)` in slab ordinal and record order. A duplicate
    /// digest keeps its first position (content addressing: the later
    /// record names the same plaintext).
    pub fn new(image: [u8; 32], drops: impl IntoIterator<Item = ([u8; 32], u32)>) -> BlockTable {
        let mut entries: Vec<DropEntry> = Vec::new();
        let mut blocks: Vec<BlockLoc> = Vec::new();
        let mut by_digest: HashMap<[u8; 32], u32> = HashMap::new();
        let mut max_block_len = 0usize;
        for (digest, len) in drops {
            if by_digest.contains_key(&digest) {
                continue;
            }
            let drop_idx = entries.len() as u32;
            let first_block = blocks.len() as u32;
            let mut off = 0usize;
            while off < len as usize {
                let block_len = (len as usize - off).min(BLOCK_BYTES);
                blocks.push(BlockLoc {
                    drop_off: off as u32,
                    len: block_len,
                });
                max_block_len = max_block_len.max(block_len);
                off += block_len;
            }
            entries.push(DropEntry {
                digest,
                len,
                first_block,
            });
            by_digest.insert(digest, drop_idx);
        }
        BlockTable {
            image,
            drops: entries,
            blocks,
            by_digest,
            max_block_len,
        }
    }

    /// The image digest (the cache namespace's first half).
    pub fn image(&self) -> [u8; 32] {
        self.image
    }

    /// The number of blocks the image has.
    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    /// The number of drops the table indexes.
    pub fn drop_count(&self) -> usize {
        self.drops.len()
    }

    /// The block index of the drop's first block, if the image has it.
    pub fn first_block(&self, digest: &[u8; 32]) -> Option<u32> {
        self.by_digest
            .get(digest)
            .map(|&idx| self.drops[idx as usize].first_block)
    }

    /// The plaintext length of the drop `digest` names.
    pub fn drop_len(&self, digest: &[u8; 32]) -> Option<usize> {
        self.by_digest
            .get(digest)
            .map(|&idx| self.drops[idx as usize].len as usize)
    }

    fn drop(&self, digest: &[u8; 32]) -> Option<&DropEntry> {
        self.by_digest
            .get(digest)
            .map(|&idx| &self.drops[idx as usize])
    }
}

// ---------------------------------------------------------------------
// The on-disk tier.
// ---------------------------------------------------------------------

/// The optional cold tier (spec 20 §9): one file per block under
/// `<root>/<image>/<block index>.blk`, header + payload, atomically
/// written, digest-verified on every read.
struct DiskTier {
    dir: PathBuf,
    max_bytes: u64,
    written: AtomicU64,
}

impl DiskTier {
    fn new(root: &Path, image: &[u8; 32], max_bytes: u64) -> DiskTier {
        DiskTier {
            dir: root.join(hex_full(image)),
            max_bytes,
            written: AtomicU64::new(0),
        }
    }

    fn path_for(&self, index: u32) -> PathBuf {
        self.dir.join(format!("{index:08x}.blk"))
    }

    /// Read and verify a block. `None` for any failure (absent, torn,
    /// digest mismatch) — the caller then decodes.
    fn read(
        &self,
        index: u32,
        expected_len: usize,
        expected: Option<&[u8; 32]>,
    ) -> Option<Vec<u8>> {
        let bytes = std::fs::read(self.path_for(index)).ok()?;
        if bytes.len() < DISK_HEADER_LEN || bytes[..8] != DISK_MAGIC {
            return None;
        }
        let len = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
        if len != expected_len || bytes.len() != DISK_HEADER_LEN + len {
            return None;
        }
        let mut stored = [0u8; 32];
        stored.copy_from_slice(&bytes[16..48]);
        let body = &bytes[DISK_HEADER_LEN..];
        if blake3::hash(body).as_bytes() != &stored {
            return None;
        }
        if let Some(expected) = expected {
            if &stored != expected {
                return None;
            }
        }
        Some(body.to_vec())
    }

    /// Write a block (tmp + rename: a partial write is invisible).
    fn write(&self, index: u32, body: &[u8], digest: &[u8; 32]) {
        if body.len() as u64 > self.max_bytes {
            return;
        }
        if std::fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let mut file_bytes = Vec::with_capacity(DISK_HEADER_LEN + body.len());
        file_bytes.extend_from_slice(&DISK_MAGIC);
        file_bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
        file_bytes.extend_from_slice(&0u32.to_le_bytes());
        file_bytes.extend_from_slice(digest);
        file_bytes.extend_from_slice(&[0u8; 16]);
        file_bytes.extend_from_slice(body);
        let target = self.path_for(index);
        let tmp = self
            .dir
            .join(format!("{index:08x}.blk.tmp-{}", std::process::id()));
        if std::fs::write(&tmp, &file_bytes).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        if std::fs::rename(&tmp, &target).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return;
        }
        let written = self
            .written
            .fetch_add(file_bytes.len() as u64, Ordering::Relaxed)
            + file_bytes.len() as u64;
        if written > self.max_bytes / 8 {
            self.written.store(0, Ordering::Relaxed);
            self.prune();
        }
    }

    /// Keep the tier under its budget: oldest files go first.
    fn prune(&self) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
        let mut total: u64 = 0;
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            total += meta.len();
            files.push((mtime, meta.len(), entry.path()));
        }
        if total <= self.max_bytes {
            return;
        }
        files.sort_by_key(|(mtime, _, _)| *mtime);
        for (_, len, path) in files {
            if total <= self.max_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
    }
}

fn hex_full(digest: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// The 16-hex-character image handle the region names, the trace and
/// the journal carry.
pub fn image_tag(image: &[u8; 32]) -> String {
    hex_prefix(image)
}

fn hex_prefix(image: &[u8; 32]) -> String {
    let mut out = String::with_capacity(16);
    for byte in &image[..8] {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

// ---------------------------------------------------------------------
// The image cache.
// ---------------------------------------------------------------------

/// The caller's block decoder: fill `out` with `out.len()` plaintext
/// bytes of the drop starting at the given offset and return the byte
/// count (a short count is EIO).
pub type BlockDecode<'a> = &'a mut dyn FnMut(usize, &mut [u8]) -> Result<usize, i32>;

/// The outcome of [`ImageCache::read`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    /// Bytes written into the caller's buffer.
    Served(usize),
    /// The cache cannot serve this read (the cache is off, the drop is
    /// unknown, or a fresh decode disagreed with the image's own content
    /// digest): the caller serves it directly.
    Bypass,
}

/// Which tier served a hit (the counters' classification).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tier {
    Memory,
    Shared,
    Disk,
}

/// What a slot holds for a given block.
enum SlotCheck {
    Ready,
    /// The slot is not (or no longer) this block's: forget it.
    Stale,
    /// The slot held this block but failed its digest: emptied.
    Rejected,
}

/// One image's block cache: the block table, the slot table over a
/// mapping, the LRU index, and the optional disk tier.
pub struct ImageCache {
    table: BlockTable,
    region: SlotRegion,
    shared: bool,
    index: Mutex<Index>,
    disk: Option<DiskTier>,
    counters: Arc<AtomicCounters>,
}

impl ImageCache {
    /// Open the cache for one image's block table: the shared region
    /// when configured and available, else anonymous memory. `None` when
    /// the cache is disabled, the image has no blocks, or no mapping is
    /// available (WASI) — every case degrades to the caller's direct
    /// decode.
    fn open(
        config: &Config,
        counters: Arc<AtomicCounters>,
        table: BlockTable,
    ) -> Option<Arc<ImageCache>> {
        if !config.enabled() || table.blocks.is_empty() {
            return None;
        }
        let geometry = Geometry::new(table.max_block_len, config.max_bytes);
        let (region, shared) = match config
            .shared
            .then(|| SlotRegion::shared(&table.image, geometry))
        {
            Some(Some(region)) => (region, true),
            _ => (SlotRegion::anon(&table.image, geometry)?, false),
        };
        let disk = config
            .disk
            .as_deref()
            .map(|root| DiskTier::new(root, &table.image, config.disk_max_bytes));
        let cache = Arc::new(ImageCache {
            table,
            region,
            shared,
            index: Mutex::new(Index::new(&geometry)),
            disk,
            counters,
        });
        cache.emit_open_event();
        Some(cache)
    }

    /// The image's block table (block count, drop lengths).
    pub fn table(&self) -> &BlockTable {
        &self.table
    }

    /// Whether the storage is a machine-wide shared region.
    pub fn is_shared(&self) -> bool {
        self.shared
    }

    /// The slot geometry `(slot_size, slot_count)`.
    pub fn geometry(&self) -> (usize, usize) {
        (
            self.region.geometry.slot_size,
            self.region.geometry.slot_count,
        )
    }

    fn emit_open_event(&self) {
        let Some(start) = trace::Start::now() else {
            return;
        };
        let (slot_size, slot_count) = self.geometry();
        let event = trace::Event::new(
            trace::Op::BlockCache,
            image_tag(&self.table.image),
            "config",
        )
        .detail("slot_bytes", trace::num(slot_size))
        .detail("slots", trace::num(slot_count))
        .detail("blocks", trace::num(self.table.block_count()))
        .detail("shared", trace::num(i32::from(self.shared)))
        .detail("disk", trace::num(i32::from(self.disk.is_some())))
        .dur(start);
        trace::emit(event);
    }

    /// Serve `[off, off + buf.len())` of the drop `drop` names, filling
    /// uncached blocks through `decode(drop_off, out)` — the caller's
    /// decoder fills `out` with the drop's plaintext from `drop_off` and
    /// returns the byte count (a short count is EIO).
    ///
    /// On a hit the window is copied straight out of the resident block:
    /// one copy into `buf`, no allocation, no decode. On a miss the
    /// block is decoded once, in place, into its slot.
    pub fn read(
        &self,
        drop: &[u8; 32],
        off: usize,
        buf: &mut [u8],
        decode: BlockDecode<'_>,
    ) -> Result<ReadOutcome, i32> {
        let Some(entry) = self.table.drop(drop).copied() else {
            return Ok(ReadOutcome::Bypass);
        };
        let drop_len = entry.len as usize;
        if off >= drop_len || buf.is_empty() {
            return Ok(ReadOutcome::Served(0));
        }
        let want = buf.len().min(drop_len - off);
        let mut done = 0usize;
        while done < want {
            let pos = off + done;
            let block_ord = (pos / BLOCK_BYTES) as u32;
            let index = entry.first_block + block_ord;
            let loc = self.table.blocks[index as usize];
            let rel = pos - block_ord as usize * BLOCK_BYTES;
            let take = (loc.len - rel).min(want - done);
            let out = &mut buf[done..done + take];
            if !self.serve_block(index, loc, &entry, rel, out, decode)? {
                let filled = decode(loc.drop_off as usize + rel, out)?;
                if filled != take {
                    return Err(libc::EIO);
                }
                AtomicCounters::add(&self.counters.served_bytes, take as u64);
            }
            done += take;
        }
        Ok(ReadOutcome::Served(done))
    }

    /// Serve one block's window into `out` from the cache (true), or
    /// report that the caller must decode it itself (false).
    fn serve_block(
        &self,
        index: u32,
        loc: BlockLoc,
        entry: &DropEntry,
        rel: usize,
        out: &mut [u8],
        decode: BlockDecode<'_>,
    ) -> Result<bool, i32> {
        let block_len = loc.len;
        if block_len > self.region.geometry.slot_size {
            return Ok(false);
        }
        // The image's own commitment to the block's content: a block that
        // is a whole drop must hash to the drop's content digest.
        let expected =
            (loc.drop_off == 0 && block_len == entry.len as usize).then_some(&entry.digest);

        let mut guard = self.index.lock().expect("block cache index poisoned");

        // 1. The in-process index.
        if let Some(&slot) = guard.slots.get(&index) {
            match self.check_slot(slot, index, block_len, expected, &mut guard) {
                SlotCheck::Ready => {
                    guard.lru.touch(slot);
                    let tier = if self.shared {
                        Tier::Shared
                    } else {
                        Tier::Memory
                    };
                    self.serve_slot(slot, rel, out, Some(tier));
                    return Ok(true);
                }
                SlotCheck::Stale => {
                    guard.slots.remove(&index);
                    guard.detach(slot);
                    self.forget_slot(&mut guard, slot);
                }
                SlotCheck::Rejected => {}
            }
        }

        // 2. A peer process's publication in the shared region.
        if self.shared {
            if let Some(slot) = self.scan_for(index) {
                match self.check_slot(slot, index, block_len, expected, &mut guard) {
                    SlotCheck::Ready => {
                        guard.slots.insert(index, slot);
                        guard.lru.touch(slot);
                        self.serve_slot(slot, rel, out, Some(Tier::Shared));
                        return Ok(true);
                    }
                    SlotCheck::Stale => {
                        guard.detach(slot);
                        self.forget_slot(&mut guard, slot);
                    }
                    SlotCheck::Rejected => {}
                }
            }
        }

        // 3. The on-disk tier.
        if let Some(disk) = &self.disk {
            if let Some(bytes) = disk.read(index, block_len, expected) {
                if let Some(slot) = self.install_block(&mut guard, index, &bytes) {
                    self.serve_slot(slot, rel, out, Some(Tier::Disk));
                } else {
                    out.copy_from_slice(&bytes[rel..rel + out.len()]);
                    AtomicCounters::add(&self.counters.hits, 1);
                    AtomicCounters::add(&self.counters.hits_disk, 1);
                    AtomicCounters::add(&self.counters.served_bytes, out.len() as u64);
                }
                return Ok(true);
            }
        }

        // 4. Decode the whole block into a slot, in place.
        if guard.in_flight.contains(&index) {
            // Another thread of this process is decoding the same block:
            // decode privately rather than wait (duplicate work beats a
            // lock convoy).
            return Ok(false);
        }
        let Some(slot) = self.take_slot(&mut guard) else {
            return Ok(false);
        };
        guard.in_flight.push(index);
        // The slot is ours (state WRITING, unlinked, unindexed): release
        // the lock so other blocks' readers proceed, and decode in place.
        drop(guard);
        let started = std::time::Instant::now();
        let filled = self
            .region
            .with_payload_mut(slot as usize, block_len, |fill| {
                decode(loc.drop_off as usize, fill)
            });
        let nanos = started.elapsed().as_nanos() as u64;
        let mut guard = self.index.lock().expect("block cache index poisoned");
        guard.in_flight.retain(|&i| i != index);
        match filled {
            Ok(n) if n == block_len => {}
            Ok(n) => {
                self.release_slot(&mut guard, slot);
                tebako_log::log!(
                    tebako_log::Level::Warn,
                    "tfs",
                    "block cache: decode filled {n} of {block_len} bytes for block {index} (EIO)"
                );
                return Err(libc::EIO);
            }
            Err(e) => {
                self.release_slot(&mut guard, slot);
                return Err(e);
            }
        }
        AtomicCounters::add(&self.counters.misses, 1);
        AtomicCounters::add(&self.counters.decompressed, 1);
        AtomicCounters::add(&self.counters.decompressed_bytes, block_len as u64);
        AtomicCounters::add(&self.counters.decompress_nanos, nanos);
        let digest = *blake3::hash(self.region.payload(slot as usize, block_len)).as_bytes();
        if let Some(expected) = expected {
            if &digest != expected {
                // The decoded plaintext disagrees with the image's own
                // content digest: serve it (the caller's decoder stays
                // the authority) but never cache it.
                self.serve_slot(slot, rel, out, None);
                self.release_slot(&mut guard, slot);
                tebako_log::log!(
                    tebako_log::Level::Warn,
                    "tfs",
                    "block cache: decoded block {index} does not match the image's content digest; served uncached"
                );
                return Ok(true);
            }
        }
        let served = self.adopt_peer(&mut guard, slot, index, block_len, &digest);
        if let Some(disk) = &self.disk {
            disk.write(
                index,
                self.region.payload(served as usize, block_len),
                &digest,
            );
        }
        self.serve_slot(served, rel, out, None);
        Ok(true)
    }

    /// Publish the freshly decoded block: if a peer process already
    /// published the same block, adopt the peer's slot and release ours;
    /// otherwise write the descriptor and the release store of READY.
    /// Returns the slot that holds the block.
    fn adopt_peer(
        &self,
        guard: &mut Index,
        slot: u32,
        index: u32,
        block_len: usize,
        digest: &[u8; 32],
    ) -> u32 {
        if self.shared {
            for peer in 0..self.region.geometry.slot_count as u32 {
                if peer == slot {
                    continue;
                }
                let desc = self.region.desc(peer as usize);
                if desc.state.load(Ordering::Acquire) == READY
                    && desc.index.load(Ordering::Relaxed) == index
                    && desc.len.load(Ordering::Relaxed) as usize == block_len
                    && desc.load_digest(Ordering::Relaxed) == *digest
                {
                    self.release_slot(guard, slot);
                    guard.slots.insert(index, peer);
                    guard.lru.touch(peer);
                    return peer;
                }
            }
        }
        let desc = self.region.desc(slot as usize);
        desc.len.store(block_len as u32, Ordering::Relaxed);
        desc.index.store(index, Ordering::Relaxed);
        desc.store_digest(digest, Ordering::Relaxed);
        desc.generation.fetch_add(1, Ordering::Relaxed);
        desc.state.store(READY, Ordering::Release);
        guard.slots.insert(index, slot);
        guard.lru.touch(slot);
        slot
    }

    /// Install bytes recovered from the disk tier into a slot and
    /// publish them, so the next read is a memory hit.
    fn install_block(&self, guard: &mut Index, index: u32, bytes: &[u8]) -> Option<u32> {
        let slot = self.take_slot(guard)?;
        self.region
            .with_payload_mut(slot as usize, bytes.len(), |dst| {
                dst.copy_from_slice(bytes);
            });
        let digest = *blake3::hash(bytes).as_bytes();
        Some(self.adopt_peer(guard, slot, index, bytes.len(), &digest))
    }

    /// Whether `slot` really holds block `index` with `block_len` bytes
    /// — and, on a region another process can write, whether its payload
    /// still hashes to the recorded digest.
    fn check_slot(
        &self,
        slot: u32,
        index: u32,
        block_len: usize,
        expected: Option<&[u8; 32]>,
        guard: &mut Index,
    ) -> SlotCheck {
        let desc = self.region.desc(slot as usize);
        if desc.state.load(Ordering::Acquire) != READY
            || desc.index.load(Ordering::Relaxed) != index
            || desc.len.load(Ordering::Relaxed) as usize != block_len
        {
            return SlotCheck::Stale;
        }
        // Our own private mapping is never written by anything else: the
        // fill's digest stands. A shared region can be written by a peer,
        // so the payload's digest is re-checked on every read.
        if !self.shared {
            return SlotCheck::Ready;
        }
        let stored = desc.load_digest(Ordering::Relaxed);
        let actual = *blake3::hash(self.region.payload(slot as usize, block_len)).as_bytes();
        let committed = expected.is_none_or(|e| &actual == e);
        if actual != stored || !committed {
            self.reject_slot(guard, slot, index);
            return SlotCheck::Rejected;
        }
        SlotCheck::Ready
    }

    /// Reject a slot whose payload failed its digest: empty it (a
    /// compare-and-swap, so a peer's fresh publication is not clobbered)
    /// and count it.
    fn reject_slot(&self, guard: &mut Index, slot: u32, index: u32) {
        let desc = self.region.desc(slot as usize);
        guard.slots.remove(&index);
        guard.detach(slot);
        if desc
            .state
            .compare_exchange(READY, EMPTY, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            desc.index.store(u32::MAX, Ordering::Relaxed);
            desc.len.store(0, Ordering::Relaxed);
            guard.release_free(slot);
        }
        AtomicCounters::add(&self.counters.rejected, 1);
        tebako_log::log!(
            tebako_log::Level::Warn,
            "tfs",
            "block cache: cached block {index} failed its digest; re-decoding"
        );
        if let Some(start) = trace::Start::now() {
            trace::emit(
                trace::Event::new(
                    trace::Op::BlockCache,
                    image_tag(&self.table.image),
                    "reject",
                )
                .detail("block", trace::num(index))
                .dur(start),
            );
        }
    }

    /// Copy the slot's `[rel, rel + out.len())` window into `out`, and
    /// count the hit when a tier served it.
    fn serve_slot(&self, slot: u32, rel: usize, out: &mut [u8], tier: Option<Tier>) {
        let payload = self.region.payload(slot as usize, rel + out.len());
        out.copy_from_slice(&payload[rel..rel + out.len()]);
        if let Some(tier) = tier {
            AtomicCounters::add(&self.counters.hits, 1);
            let counter = match tier {
                Tier::Memory => &self.counters.hits_memory,
                Tier::Shared => &self.counters.hits_shared,
                Tier::Disk => &self.counters.hits_disk,
            };
            AtomicCounters::add(counter, 1);
        }
        AtomicCounters::add(&self.counters.served_bytes, out.len() as u64);
    }

    /// Scan the slot table for a READY slot holding block `index`.
    fn scan_for(&self, index: u32) -> Option<u32> {
        for slot in 0..self.region.geometry.slot_count as u32 {
            let desc = self.region.desc(slot as usize);
            if desc.state.load(Ordering::Acquire) == READY
                && desc.index.load(Ordering::Relaxed) == index
            {
                return Some(slot);
            }
        }
        None
    }

    /// Take a slot for writing: a free one, else the LRU tail (claimed
    /// with a compare-and-swap so a peer's rewrite is never clobbered),
    /// else any EMPTY slot the index does not know (a peer's rejection,
    /// or a fresh index over an existing region).
    fn take_slot(&self, guard: &mut Index) -> Option<u32> {
        while let Some(slot) = guard.free.pop() {
            let desc = self.region.desc(slot as usize);
            if desc
                .state
                .compare_exchange(EMPTY, WRITING, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                return Some(slot);
            }
        }
        while let Some(victim) = guard.lru.peek_back() {
            let desc = self.region.desc(victim as usize);
            if desc
                .state
                .compare_exchange(READY, WRITING, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                let old = desc.index.load(Ordering::Relaxed);
                guard.slots.remove(&old);
                guard.detach(victim);
                AtomicCounters::add(&self.counters.evictions, 1);
                self.region.discard_slot(victim as usize);
                return Some(victim);
            }
            guard.detach(victim);
        }
        for slot in 0..self.region.geometry.slot_count as u32 {
            let desc = self.region.desc(slot as usize);
            if desc
                .state
                .compare_exchange(EMPTY, WRITING, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                return Some(slot);
            }
        }
        None
    }

    /// Return a claimed slot to the free list (the block was not
    /// published: a failed decode, a digest mismatch).
    fn release_slot(&self, guard: &mut Index, slot: u32) {
        let desc = self.region.desc(slot as usize);
        desc.index.store(u32::MAX, Ordering::Relaxed);
        desc.len.store(0, Ordering::Relaxed);
        desc.state.store(EMPTY, Ordering::Release);
        guard.detach(slot);
        guard.release_free(slot);
    }

    /// Forget a slot the descriptor says is not ours any more: unlink it
    /// from the LRU and return it to the free list only when it is
    /// EMPTY (a peer may have claimed it).
    fn forget_slot(&self, guard: &mut Index, slot: u32) {
        let desc = self.region.desc(slot as usize);
        if desc.state.load(Ordering::Acquire) == EMPTY {
            guard.release_free(slot);
        }
    }

    /// Corrupt a resident slot's payload in place (the poison test's
    /// seam: the recorded digest no longer describes the bytes).
    #[cfg(test)]
    pub(crate) fn poison_slot_for_test(&self, slot: usize) {
        let desc = self.region.desc(slot);
        let len = desc.len.load(Ordering::Relaxed) as usize;
        self.region.with_payload_mut(slot, len, |payload| {
            for byte in payload.iter_mut() {
                *byte ^= 0xA5;
            }
        });
    }
}

// ---------------------------------------------------------------------
// The process-wide cache.
// ---------------------------------------------------------------------

/// The process's block cache: the configuration, one [`ImageCache`] per
/// image digest (opened once, shared by every mount of that image), and
/// the counters.
pub struct BlockCache {
    config: Config,
    counters: Arc<AtomicCounters>,
    images: Mutex<HashMap<[u8; 32], Option<Arc<ImageCache>>>>,
}

impl BlockCache {
    /// A cache with an explicit configuration.
    pub fn new(config: Config) -> BlockCache {
        BlockCache {
            config,
            counters: Arc::new(AtomicCounters::default()),
            images: Mutex::new(HashMap::new()),
        }
    }

    /// The cache's configuration.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The cache for `image`, opened on first use from the image's drop
    /// list `(digest, plaintext length)` in slab/record order. `None`
    /// when the cache is disabled or cannot hold this image.
    pub fn image(
        &self,
        image: [u8; 32],
        drops: impl IntoIterator<Item = ([u8; 32], u32)>,
    ) -> Option<Arc<ImageCache>> {
        if !self.config.enabled() {
            return None;
        }
        let table = BlockTable::new(image, drops);
        let mut images = self.images.lock().expect("block cache images poisoned");
        if let Some(entry) = images.get(&image) {
            return entry.clone();
        }
        let opened = ImageCache::open(&self.config, Arc::clone(&self.counters), table);
        images.insert(image, opened.clone());
        opened
    }

    /// The counters' snapshot.
    pub fn counters(&self) -> Counters {
        self.counters.snapshot()
    }
}

static GLOBAL: OnceLock<Arc<BlockCache>> = OnceLock::new();

/// The process's block cache, configured from the environment on first
/// use ([`Config::from_env`]).
pub fn global() -> &'static Arc<BlockCache> {
    GLOBAL.get_or_init(|| Arc::new(BlockCache::new(Config::from_env())))
}

/// The process cache's counters.
pub fn counters() -> Counters {
    global().counters()
}

/// Emit the counters as one `blockcache` trace event (verdict
/// `summary`). A no-op when the trace bus is disarmed.
pub fn emit_trace_summary(counters: &Counters) {
    let Some(start) = trace::Start::now() else {
        return;
    };
    let event = trace::Event::new(trace::Op::BlockCache, "", "summary")
        .detail("hits", trace::num(counters.hits))
        .detail("hits_memory", trace::num(counters.hits_memory))
        .detail("hits_shared", trace::num(counters.hits_shared))
        .detail("hits_disk", trace::num(counters.hits_disk))
        .detail("misses", trace::num(counters.misses))
        .detail("decompressed", trace::num(counters.decompressed))
        .detail(
            "decompressed_bytes",
            trace::num(counters.decompressed_bytes),
        )
        .detail(
            "decompress_us",
            trace::num(counters.decompress_nanos / 1_000),
        )
        .detail("served_bytes", trace::num(counters.served_bytes))
        .detail("rejected", trace::num(counters.rejected))
        .detail("evictions", trace::num(counters.evictions))
        .dur(start);
    trace::emit(event);
}

/// [`emit_trace_summary`] from the process cache's counters.
pub fn emit_summary() {
    emit_trace_summary(&counters());
}

/// Journal the process cache's counters as one `block-cache` line
/// (spec 40's audit stream). Call it from a point where path operations
/// are safe (a CLI command's end, the driver's boot end) — never from
/// inside a host check (`crate::journal`'s fd discipline).
pub fn journal_summary() {
    if let Some(journal) = crate::journal::open_journal() {
        journal_summary_to(&journal, &counters());
    }
}

/// Journal a counters snapshot to an already-open journal file.
pub fn journal_summary_to(journal: &std::fs::File, counters: &Counters) {
    crate::journal::journal_block_cache(
        journal,
        counters.hits,
        counters.misses,
        counters.decompressed,
        counters.decompressed_bytes,
        counters.rejected,
    );
}

#[cfg(test)]
mod tests;
