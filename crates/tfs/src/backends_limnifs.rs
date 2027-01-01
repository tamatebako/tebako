//! LimniFS backend (spec 20, image format 5) over `limnifs-core` — pure
//! safe Rust (no FFI, so the `unsafe`-at-FFI-boundary rule never
//! triggers), read-only forever (the transforms law: COW/ENC stack
//! above it unchanged).
//!
//! ## The self-contained image layout
//!
//! A stock LimniFS artifact is a manifest plus `file:`-located sidecar
//! slabs. A tebako payload is ONE file, so the tebako writer path
//! (`tfs mkimage --format limnifs`, `tebako press --format limnifs`)
//! emits the writer's manifest bytes verbatim followed by every slab in
//! slab-ordinal order:
//!
//! ```text
//! [manifest header][feature flags][metadata_reference][slab_index]
//! [history][slab 0 (LIM1…)][slab 1 (LIM1…)]…
//! ```
//!
//! Mount-open therefore parses, from the image byte slice (spec 20 §4):
//! `ManifestCursor` → `parse_manifest_header` → `parse_metadata_reference`
//! → `parse_metadata_blob` (inline metadata is REQUIRED — a `file:`
//! metadata sidecar would be a second artifact) → `parse_slab_index` →
//! `parse_history` → per-slab header validation; the slab regions are
//! then handed to `SlabStore` behind `CachedSlabStore` (limnifs#192's
//! read path: SIEVE drop cache + seekable-frame cache). Drops
//! materialize per read window — a seekable drop decodes only the
//! covering 256 KiB container frames (tebako#464's fix).
//!
//! `LIM1` is a SECTION magic inside the image, never an offset-0 image
//! magic — detection keys on `LMFS` only (spec 20 §3).
//!
//! ## The decompressed-block cache (spec 20 §9, tebako#1442)
//!
//! Reads flow through the machine-wide decompressed-block cache
//! (`crate::block_cache`): a drop's plaintext is addressed as 256 KiB
//! blocks under `(image digest, block index)`, so a hit is a slice of a
//! resident block and a miss decodes one block through the slab engine
//! (`decode_drop_window` — the same call the direct path makes). The
//! cache never changes an answer: a block whose decode or cached copy
//! fails its digest is re-decoded, and any cache failure degrades to the
//! direct path.
//!
//! ## Error mapping (spec 20 §4, errno-valued, named, never silent)
//!
//! `TooShort`/`BadMagic`/`Corrupt` → `EINVAL` at mount-open (not a
//! limnifs image / broken structural invariant / metadata checksum);
//! `UnsupportedFeature` → `ENOTSUP` naming the feature (on the
//! `TEBAKO_DEBUG` log — the errno channel carries the code); while
//! serving, `Corrupt` → `EIO`, `UnsupportedFeature` → `ENOTSUP`, path
//! misses → `ENOENT`.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use limnifs_core::{
    dir_node_hash, parse_feature_flags_section, parse_history, parse_manifest_header,
    parse_metadata_blob, parse_metadata_reference_with_ceilings, parse_slab, parse_slab_header,
    parse_slab_index,
    slab_cache::CachedSlabStore,
    slab_source::SlabSource as LimnifsSlabSource,
    slab_store::{SlabSource, SlabStore},
    ContentHandle, CoreError, Inode, ManifestCursor, ManifestHeader, MetadataBlob, SlabIndex,
    DEFAULT_LOCATOR_MAX_URI_BYTES, SLAB_HEADER_LEN,
};
#[cfg(feature = "backend-remote")]
use limnifs_core::{PagedSlabSet, PositionedReader};

use crate::backend::{Backend, EntryType, RawDirEntry, RawStat};
use crate::block_cache::{self, BlockCache, ImageCache, ReadOutcome};
#[cfg(feature = "backend-remote")]
use crate::source::{read_exact_at, ByteSource};

/// The slab section magic (`LIM1`) — a section marker inside the
/// image, checked at the slab-region boundary (spec 20 §3).
const SLAB_MAGIC: &[u8; 4] = b"LIM1";

/// Nanoseconds per second, for the `mtime_ns` → `RawStat` seconds
/// truncation (spec 20 §8).
const NANOS_PER_SEC: u64 = 1_000_000_000;

/// The slab-serving engine behind the backend: the limnifs#192 cached
/// store for resident images (SIEVE drop cache + seekable-frame cache),
/// or — the `backend-remote` feature — limnifs-core 0.3.57's
/// `PagedSlabSet` for a sourced image (record tables parsed eagerly
/// over the byte source; drop payload bytes fetched on demand, spec 39
/// §2). Both ride limnifs-core's `slab_source::SlabSource` trait, so
/// the read path below speaks one vocabulary; the cached store keeps
/// its seekable-frame fast path through the trait's
/// `decoded_range_into` override (tebako#464 does not regress).
enum SlabServing {
    /// Resident image: `SlabStore` behind `CachedSlabStore` (boxed —
    /// the cached store is ~5× the paged set; one indirection keeps the
    /// enum small, one per mount so the deref is never hot).
    Cached(Box<CachedSlabStore>),
    /// Sourced image (spec 39): paged slabs over the byte source.
    #[cfg(feature = "backend-remote")]
    Paged(PagedSlabSet),
}

impl SlabServing {
    /// The `[off, off + buf.len())` window of one drop's plaintext
    /// (the trait's zero-copy ranged decode — see `drop_window`).
    fn decoded_range_into(
        &self,
        drop_id: &[u8; 32],
        off: u64,
        buf: &mut [u8],
    ) -> Option<Result<usize, CoreError>> {
        match self {
            SlabServing::Cached(store) => {
                LimnifsSlabSource::decoded_range_into(store.as_ref(), drop_id, off, buf)
            }
            #[cfg(feature = "backend-remote")]
            SlabServing::Paged(set) => {
                LimnifsSlabSource::decoded_range_into(set, drop_id, off, buf)
            }
        }
    }

    /// Number of slabs (the info surface).
    fn slab_count(&self) -> usize {
        match self {
            SlabServing::Cached(store) => store.slab_count(),
            #[cfg(feature = "backend-remote")]
            SlabServing::Paged(set) => set.slab_count(),
        }
    }

    /// Number of unique drops indexed (the info surface).
    fn drop_count(&self) -> usize {
        match self {
            SlabServing::Cached(store) => store.drop_count(),
            #[cfg(feature = "backend-remote")]
            SlabServing::Paged(set) => set.drop_count(),
        }
    }

    /// The SIEVE cache counters (the tebako#464 regression tests) —
    /// the resident engine only; a paged set has no drop cache of its
    /// own (the byte source's block cache is the law there).
    #[cfg(test)]
    fn cache_stats(&self) -> Option<limnifs_core::slab_cache::CacheStats> {
        match self {
            SlabServing::Cached(store) => Some(store.cache_stats()),
            #[cfg(feature = "backend-remote")]
            SlabServing::Paged(_) => None,
        }
    }
}

/// A mounted LimniFS image.
pub struct LimnifsBackend {
    /// Parsed manifest header (versions for the info surface).
    header: ManifestHeader,
    /// The parsed metadata blob (inodes + directory nodes).
    blob: MetadataBlob,
    /// Inode number → `blob.inodes` index, built once at open (O(N)).
    /// The blob's own `inode_by_number` is a linear scan, which made
    /// both mount-open's path walk and every served lookup O(N) per
    /// call (tebako#1057).
    by_number: HashMap<u64, usize>,
    /// Directory-node hash → `blob.dir_nodes` index, each node's hash
    /// computed once at open. The blob's own `dir_node_by_hash`
    /// re-hashes every candidate per probe (O(M) BLAKE3 per lookup).
    by_dir_hash: HashMap<[u8; 32], usize>,
    /// Path → inode number (keys relative, no leading slash; `""` is
    /// the root), built once at open (O(N)) for O(1) lookups.
    paths: HashMap<String, u64>,
    /// The root directory's inode number.
    root: u64,
    /// The appended slabs behind the serving engine (see
    /// [`SlabServing`]). A windowed read of a seekable drop on the
    /// resident engine decodes only the covering 256 KiB container
    /// frames; a monolithic drop decodes once and caches whole. On the
    /// paged engine the covering GROUPS of the slab window are fetched
    /// (digest-verified) and the drop decodes whole.
    store: SlabServing,
    /// Section spans for `image_info_json` (`tfs info --backend-json`).
    sections: Vec<(&'static str, usize)>,
    /// Per-slab drop counts (the info surface).
    slab_drop_counts: Vec<usize>,
    /// Whole-image byte length at open (the info surface; the slab
    /// bytes themselves are owned by `store` after open).
    image_bytes: usize,
    /// The decompressed-block cache over this image (spec 20 §9,
    /// tebako#1442): the machine-wide block cache, keyed by `(image
    /// digest, block index)`. `None` when the cache is disabled or
    /// cannot hold this image — every read then takes the direct path.
    blocks: Option<Arc<ImageCache>>,
    /// Whether `blocks` came from the process-global cache (so a
    /// teardown emits the process's counters).
    global_cache: bool,
}

/// `CachedSlabStore` carries no `Debug` impl; the test suite's
/// `unwrap_err()` needs one, so spell out a minimal surface.
impl std::fmt::Debug for LimnifsBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LimnifsBackend")
            .field("root", &self.root)
            .field("image_bytes", &self.image_bytes)
            .finish_non_exhaustive()
    }
}

/// The teardown counters (spec 20 §9): an unmount of a backend that
/// used the process-global cache emits the one `blockcache` trace
/// `summary` event. A bare `write(2)` on the armed channel — no path
/// operation, so a drop under any lock stays safe (spec 25's fd rule).
impl Drop for LimnifsBackend {
    fn drop(&mut self) {
        if self.global_cache {
            block_cache::emit_summary();
        }
    }
}

/// Mount-open mapping (spec 20 §4): `TooShort`/`BadMagic`/`Corrupt` →
/// `EINVAL`, `UnsupportedFeature` → `ENOTSUP`. The named reason rides
/// the debug log — the errno channel carries the code.
fn open_error(e: CoreError) -> i32 {
    let errno = match &e {
        CoreError::UnsupportedFeature { .. } => libc::ENOTSUP,
        CoreError::TooShort { .. } | CoreError::BadMagic { .. } | CoreError::Corrupt { .. } => {
            libc::EINVAL
        }
    };
    tebako_log::log!(
        tebako_log::Level::Trace,
        "tfs",
        "limnifs mount-open failed: {e} (errno {errno})"
    );
    errno
}

/// A feature the adapter does not implement is refused by NAME on the
/// debug log and by `ENOTSUP` on the errno channel (spec 20 §5's
/// compiled-out/unsupported rule: never a silent re-route).
fn unsupported(what: String) -> i32 {
    tebako_log::log!(
        tebako_log::Level::Warn,
        "tfs",
        "limnifs: unsupported feature: {what} (ENOTSUP)"
    );
    libc::ENOTSUP
}

/// Serving-side mapping (spec 20 §4): `Corrupt` → `EIO`,
/// `UnsupportedFeature` → `ENOTSUP`.
fn serve_error(e: CoreError) -> i32 {
    match &e {
        CoreError::UnsupportedFeature { .. } => libc::ENOTSUP,
        CoreError::TooShort { .. } | CoreError::BadMagic { .. } | CoreError::Corrupt { .. } => {
            libc::EIO
        }
    }
}

/// Normalize an in-image path: no leading or trailing `/`, `""` for root.
fn normalize(path: &str) -> &str {
    path.trim_start_matches('/').trim_end_matches('/')
}

/// The manifest-prefix walk's yield: everything mount-open parses
/// before the slab region (header → feature flags → metadata reference
/// + inline blob → slab index → history — the self-delimiting walk,
///   spec 20 §4), shared by the resident open ([`LimnifsBackend::from_image`])
///   and the sourced open ([`LimnifsBackend::from_source`], spec 39 §2).
struct PrefixWalk {
    /// The parsed manifest header.
    header: ManifestHeader,
    /// The parsed metadata blob (inodes + directory nodes).
    blob: MetadataBlob,
    /// Inode number → `blob.inodes` index (first occurrence wins, the
    /// blob's own `inode_by_number` semantics).
    by_number: HashMap<u64, usize>,
    /// Directory-node hash → `blob.dir_nodes` index (first occurrence
    /// wins, the blob's own `dir_node_by_hash` semantics).
    by_dir_hash: HashMap<[u8; 32], usize>,
    /// Path → inode number (Backend-convention keys).
    paths: HashMap<String, u64>,
    /// The root directory's inode number.
    root: u64,
    /// The parsed slab index.
    slab_index: SlabIndex,
    /// Section spans for `image_info_json`.
    sections: Vec<(&'static str, usize)>,
    /// The cursor position the slab region starts at (after history).
    slabs_start: usize,
    /// The image's content identity: the `metadata_reference` hash
    /// (BLAKE3 over the inline metadata blob, verified above) — the
    /// block cache's namespace (spec 20 §9).
    image_digest: [u8; 32],
}

/// Run the self-delimiting manifest walk over `data` (resident or the
/// fetched prefix): every structural failure maps per the module's
/// error law (EINVAL/ENOTSUP), a `TooShort` included — on a RESIDENT
/// buffer that is the final answer; the sourced open's growth loop
/// treats it as "fetch more" until EOF makes it final.
fn parse_manifest_prefix(data: &[u8]) -> Result<PrefixWalk, i32> {
    let mut cursor = ManifestCursor::new(data);

    let header = parse_manifest_header(&mut cursor).map_err(open_error)?;
    let header_end = cursor.position();

    let flags = parse_feature_flags_section(&mut cursor).map_err(open_error)?;
    for entry in &flags.entries {
        if entry.required {
            return Err(unsupported(format!(
                "required feature flag 0x{:04X}",
                entry.flag_id
            )));
        }
        // Optional flags are silently ignored (limnifs spec §18's
        // unknown-flag policy).
    }
    let flags_end = cursor.position();

    let meta_ref = parse_metadata_reference_with_ceilings(
        &mut cursor,
        DEFAULT_LOCATOR_MAX_URI_BYTES,
        crate::LIMNIFS_INLINE_METADATA_MAX_BYTES,
    )
    .map_err(open_error)?;
    let meta_ref_end = cursor.position();
    let Some(blob_bytes) = meta_ref.inline_metadata.as_deref() else {
        return Err(unsupported(
            "external metadata locator (a self-contained tebako image inlines the metadata blob)"
                .to_string(),
        ));
    };
    // The reference's hash commits to the uncompressed blob: a
    // checksum failure is Corrupt at mount-open → EINVAL (spec 20 §4).
    if limnifs_core::hash_section(blob_bytes) != meta_ref.metadata_hash {
        return Err(open_error(CoreError::Corrupt {
            reason: "metadata blob does not match the metadata_reference hash".to_string(),
        }));
    }
    let timing = crate::trace::timing_armed().then(std::time::Instant::now);
    let blob = parse_metadata_blob(&mut ManifestCursor::new(blob_bytes)).map_err(open_error)?;
    if let Some(t) = timing {
        crate::metrics::record_decompress_path(
            "<manifest:metadata>",
            1,
            blob_bytes.len() as u64,
            t.elapsed().as_micros() as u64,
        );
    }
    let root = blob.root_inode_number().ok_or_else(|| {
        open_error(CoreError::Corrupt {
            reason: "no unique root directory inode".to_string(),
        })
    })?;

    // The open-time lookup indices (tebako#1057): the blob's own
    // `inode_by_number`, `dir_node_by_hash`, and `build_path_index` are
    // linear scans — the dir-node one re-serializes and re-hashes every
    // candidate per probe — so a mount-open over them is O(N²) in the
    // inode count (measured: ~1 s at 10k inodes, ~5.6 s at 20k, ~19 s
    // at 40k, release build). The preload constructor re-mounts every
    // declared image in every spawned child process, so a
    // gem-closure-scale image turned each child's dyld initializer into
    // minutes of compute and the parent parked on a child that never
    // finished starting. Build the maps once, here: O(N) open, O(1)
    // lookups.
    let mut by_number: HashMap<u64, usize> = HashMap::with_capacity(blob.inodes.len());
    for (idx, inode) in blob.inodes.iter().enumerate() {
        by_number.entry(inode.number).or_insert(idx);
    }
    let mut by_dir_hash: HashMap<[u8; 32], usize> = HashMap::with_capacity(blob.dir_nodes.len());
    for (idx, node) in blob.dir_nodes.iter().enumerate() {
        by_dir_hash
            .entry(dir_node_hash(&node.entries))
            .or_insert(idx);
    }

    // The path walk the blob's own `build_path_index` runs (BFS from
    // the root, every entry indexed), but over the O(1) maps. The
    // limnifs index is absolute (`/a/b`); the Backend trait speaks
    // relative paths (`a/b`, `""` for root), so the walk builds
    // relative keys directly.
    let mut paths: HashMap<String, u64> =
        HashMap::with_capacity(blob.inodes.len().saturating_add(1));
    paths.insert(String::new(), root);
    let mut queue: VecDeque<(u64, String)> = VecDeque::with_capacity(blob.inodes.len());
    queue.push_back((root, String::new()));
    while let Some((number, prefix)) = queue.pop_front() {
        let Some(&inode_idx) = by_number.get(&number) else {
            continue;
        };
        let ContentHandle::Directory(dir_hash) = &blob.inodes[inode_idx].content_handle else {
            continue;
        };
        let Some(&node_idx) = by_dir_hash.get(dir_hash) else {
            continue;
        };
        for entry in &blob.dir_nodes[node_idx].entries {
            let path = if prefix.is_empty() {
                entry.name.clone()
            } else {
                format!("{prefix}/{}", entry.name)
            };
            paths.insert(path.clone(), entry.inode_number);
            queue.push_back((entry.inode_number, path));
        }
    }

    let slab_index = parse_slab_index(&mut cursor).map_err(open_error)?;
    let slab_index_end = cursor.position();

    // The writer always emits a history section after the slab
    // index; parsing it lands the cursor exactly on the slab region.
    let _history = parse_history(&mut cursor).map_err(open_error)?;
    let history_end = cursor.position();

    let sections: Vec<(&'static str, usize)> = vec![
        ("MANIFEST_HEADER", header_end),
        ("FEATURE_FLAGS", flags_end - header_end),
        ("METADATA_REFERENCE", meta_ref_end - flags_end),
        ("SLAB_INDEX", slab_index_end - meta_ref_end),
        ("HISTORY", history_end - slab_index_end),
    ];

    Ok(PrefixWalk {
        header,
        blob,
        by_number,
        by_dir_hash,
        paths,
        root,
        slab_index,
        sections,
        slabs_start: history_end,
        image_digest: meta_ref.metadata_hash,
    })
}

/// Open the image's decompressed-block cache (spec 20 §9): the
/// caller's explicit cache, else the process-global one. The bool says
/// whether the result came from the process-global cache, which gates
/// the teardown counters event.
fn open_blocks(
    cache: Option<Arc<BlockCache>>,
    image: [u8; 32],
    drops: Vec<([u8; 32], u32)>,
) -> (Option<Arc<ImageCache>>, bool) {
    match cache {
        Some(cache) => (cache.image(image, drops), false),
        None => (block_cache::global().image(image, drops), true),
    }
}

impl LimnifsBackend {
    /// Open a self-contained limnifs image (module doc layout) held in
    /// memory. Every mount source (whole file, file region, memory) is
    /// read into one owned byte slice and funnels here — spec 11 §5's
    /// four mount-source kinds all serve one `&[u8]` core. Reads go
    /// through the process's decompressed-block cache (spec 20 §9).
    pub fn from_image(data: Vec<u8>) -> Result<LimnifsBackend, i32> {
        LimnifsBackend::from_image_with_cache(data, None)
    }

    /// [`LimnifsBackend::from_image`] with an explicit block cache
    /// (`None` = the process-global cache) — the seam the block-cache
    /// tests configure.
    pub fn from_image_with_cache(
        data: Vec<u8>,
        cache: Option<Arc<BlockCache>>,
    ) -> Result<LimnifsBackend, i32> {
        let walk = parse_manifest_prefix(&data)?;

        let mut slab_drop_counts: Vec<usize> = Vec::with_capacity(walk.slab_index.len());
        let mut sources: Vec<SlabSource> = Vec::with_capacity(walk.slab_index.len());
        let mut drops: Vec<([u8; 32], u32)> = Vec::new();
        let mut pos = walk.slabs_start;
        if walk.slab_index.is_empty() {
            if pos != data.len() {
                return Err(open_error(CoreError::Corrupt {
                    reason: format!(
                        "{} trailing bytes after the manifest of a slab-less image",
                        data.len() - pos
                    ),
                }));
            }
        } else {
            for entry in &walk.slab_index.entries {
                if data.len() < pos.saturating_add(SLAB_HEADER_LEN)
                    || &data[pos..pos.saturating_add(4)] != SLAB_MAGIC
                {
                    // Slab bytes are missing (external `file:` locators —
                    // a second artifact) or a trailing manifest section
                    // this adapter does not know (profile descriptor,
                    // dictionary, …) sits before the slab region.
                    return Err(unsupported(format!(
                        "slab ordinal {} is not appended to the image (external locator or unknown trailing section)",
                        entry.slab_id.ordinal
                    )));
                }
                let mut slab_cursor = ManifestCursor::at_start(&data, pos).map_err(open_error)?;
                let slab_header = parse_slab_header(&mut slab_cursor).map_err(open_error)?;
                if slab_header.is_sealed() {
                    return Err(unsupported(
                        "AEAD-sealed slab (tebako-side encryption stays the ENC transform)"
                            .to_string(),
                    ));
                }
                if slab_header.slab_id != entry.slab_id {
                    return Err(open_error(CoreError::Corrupt {
                        reason: format!(
                            "appended slab id (ordinal {}) does not match the slab_index entry (ordinal {})",
                            slab_header.slab_id.ordinal, entry.slab_id.ordinal
                        ),
                    }));
                }
                let total = usize::try_from(slab_header.total_length).map_err(|_| {
                    open_error(CoreError::Corrupt {
                        reason: "slab total_length exceeds usize".to_string(),
                    })
                })?;
                let Some(end) = pos.checked_add(total) else {
                    return Err(libc::EINVAL);
                };
                if end > data.len() {
                    return Err(open_error(CoreError::TooShort {
                        have: data.len() - pos,
                        need: total,
                    }));
                }
                let view = parse_slab(&data[pos..end]).map_err(open_error)?;
                slab_drop_counts.push(view.drop_records().len());
                for record in view.drop_records() {
                    drops.push((*record.drop_id.as_bytes(), record.plaintext_len));
                }
                // The slab region moves into the slab store (owned — the
                // mount sources all arrive as one in-memory image, so the
                // store's `Memory` source is a same-size move, and the
                // image Vec itself is dropped at the end of open).
                sources.push(SlabSource::Memory(data[pos..end].to_vec()));
                pos = end;
            }
            if pos != data.len() {
                return Err(open_error(CoreError::Corrupt {
                    reason: format!(
                        "{} trailing bytes after the last appended slab",
                        data.len() - pos
                    ),
                }));
            }
        }

        // The read path (limnifs#192): the store parses each slab once,
        // then serves drops through the SIEVE drop cache and the
        // seekable-frame cache — a windowed pread of a seekable drop
        // decodes only the covering 256 KiB frames, never the whole drop.
        let image_bytes = data.len();
        let store = SlabStore::from_sources(sources).map_err(open_error)?;
        let store = CachedSlabStore::with_frame_budget(
            store,
            limnifs_core::slab_cache::DEFAULT_CACHE_CAPACITY,
            limnifs_core::slab_cache::DEFAULT_CACHE_BYTES,
            limnifs_core::slab_cache::DEFAULT_FRAME_CACHE_BYTES,
        );
        let (blocks, global_cache) = open_blocks(cache, walk.image_digest, drops);

        Ok(LimnifsBackend {
            header: walk.header,
            blob: walk.blob,
            by_number: walk.by_number,
            by_dir_hash: walk.by_dir_hash,
            paths: walk.paths,
            root: walk.root,
            store: SlabServing::Cached(Box::new(store)),
            sections: walk.sections,
            slab_drop_counts,
            image_bytes,
            blocks,
            global_cache,
        })
    }

    /// Open a self-contained limnifs image served by a byte source
    /// (spec 39 §2 — the sourced open beside [`LimnifsBackend::from_image`]):
    /// mount-open fetches, THROUGH THE SOURCE (and therefore through
    /// its digest verification), the manifest prefix — the same
    /// self-delimiting walk [`parse_manifest_prefix`] performs,
    /// re-driven over a growing fetched window — and each slab's
    /// 56-byte header; the record tables parse eagerly over the paged
    /// slab set; slab drop payload bytes arrive on demand at `pread`
    /// time. The wire format is untouched (spec 39 §9): every limnifs
    /// image ever published opens this way.
    #[cfg(feature = "backend-remote")]
    pub fn from_source(source: Arc<dyn ByteSource>) -> Result<LimnifsBackend, i32> {
        LimnifsBackend::from_source_with_cache(source, None)
    }

    /// [`LimnifsBackend::from_source`] with an explicit block cache
    /// (`None` = the process-global cache).
    #[cfg(feature = "backend-remote")]
    pub fn from_source_with_cache(
        source: Arc<dyn ByteSource>,
        cache: Option<Arc<BlockCache>>,
    ) -> Result<LimnifsBackend, i32> {
        /// The prefix growth quantum. One group (4 MiB) would make the
        /// typical open one fetch; 1 MiB keeps a SMALL image's open
        /// cheap while the remote source's group cache makes the extra
        /// window reads free (cache hits inside a seeded group).
        const PREFIX_CHUNK: usize = 1024 * 1024;

        let source_error = |e: crate::source::SourceError| {
            tebako_log::log!(
                tebako_log::Level::Warn,
                "tfs",
                "limnifs: sourced mount-open failed: {e} (errno {})",
                e.errno()
            );
            e.errno()
        };

        // The growth loop: fetch the prefix a chunk at a time, re-drive
        // the walk after each growth; `TooShort` means "fetch more"
        // until EOF makes it the final EINVAL (a truncated image).
        let mut prefix: Vec<u8> = Vec::new();
        let walk = loop {
            let chunk = source
                .read_at(prefix.len() as u64, PREFIX_CHUNK)
                .map_err(source_error)?;
            let eof = chunk.len() < PREFIX_CHUNK;
            prefix.extend_from_slice(&chunk);
            match parse_manifest_prefix(&prefix) {
                Ok(walk) => break walk,
                Err(errno) if !eof => {
                    // Only a short buffer justifies another round; any
                    // other failure is final on any prefix length.
                    // (`TooShort` maps to EINVAL — the only errno the
                    // walk's failure law produces for a shortfall.)
                    if errno != libc::EINVAL {
                        return Err(errno);
                    }
                    // EINVAL could equally be a genuine structural
                    // failure visible early (bad magic): growth cannot
                    // heal those, but it cannot change their answer
                    // either — re-driving to EOF keeps ONE code path,
                    // and the prefix is bounded by the image's own
                    // size. The bad-magic case fails fast anyway: the
                    // mount layer sniffs LMFS before calling here.
                    if eof {
                        return Err(errno);
                    }
                }
                Err(errno) => return Err(errno),
            }
        };

        // The slab region walk: each slab's header only (the record
        // tables and payloads ride the paged set below).
        let mut pos = walk.slabs_start as u64;
        let mut readers: Vec<Arc<dyn PositionedReader>> = Vec::with_capacity(walk.slab_index.len());
        if !walk.slab_index.is_empty() {
            for entry in &walk.slab_index.entries {
                let header_bytes =
                    read_exact_at(source.as_ref(), pos, SLAB_HEADER_LEN).map_err(source_error)?;
                if &header_bytes[..4] != SLAB_MAGIC {
                    return Err(unsupported(format!(
                        "slab ordinal {} is not appended to the image (external locator or unknown trailing section)",
                        entry.slab_id.ordinal
                    )));
                }
                let mut slab_cursor = ManifestCursor::new(&header_bytes);
                let slab_header = parse_slab_header(&mut slab_cursor).map_err(open_error)?;
                if slab_header.is_sealed() {
                    return Err(unsupported(
                        "AEAD-sealed slab (tebako-side encryption stays the ENC transform)"
                            .to_string(),
                    ));
                }
                if slab_header.slab_id != entry.slab_id {
                    return Err(open_error(CoreError::Corrupt {
                        reason: format!(
                            "appended slab id (ordinal {}) does not match the slab_index entry (ordinal {})",
                            slab_header.slab_id.ordinal, entry.slab_id.ordinal
                        ),
                    }));
                }
                let Some(end) = pos.checked_add(slab_header.total_length) else {
                    return Err(libc::EINVAL);
                };
                // The closure adapter (spec 39 §2's design): one
                // positioned reader per slab, offsets rebased to the
                // slab's image span. The source's digest verification
                // rides underneath — every byte the paged set fetches
                // arrives verified.
                let src = Arc::clone(&source);
                readers.push(
                    Arc::new(move |off: u64, len: usize| -> Result<Vec<u8>, CoreError> {
                        src.read_at(pos + off, len).map_err(|e| CoreError::Corrupt {
                            reason: format!("the lazy byte source: {e}"),
                        })
                    }) as Arc<dyn PositionedReader>,
                );
                pos = end;
            }
        }
        // The trailing-garbage check (the resident open's `pos !=
        // data.len()` law): one EOF probe at the region's end.
        if !source.read_at(pos, 1).map_err(source_error)?.is_empty() {
            return Err(open_error(CoreError::Corrupt {
                reason: "trailing bytes after the last appended slab".to_string(),
            }));
        }

        // The record tables parse EAGERLY over the paged set (the
        // covering groups fetch through the source's verification);
        // drop payloads arrive at pread time.
        let set = PagedSlabSet::open(readers).map_err(open_error)?;
        let slab_drop_counts: Vec<usize> = (0..set.slab_count())
            .map(|ordinal| {
                set.slab(ordinal)
                    .map(|slab| slab.drop_records().len())
                    .unwrap_or(0)
            })
            .collect();
        let mut drops: Vec<([u8; 32], u32)> = Vec::new();
        for ordinal in 0..set.slab_count() {
            if let Some(slab) = set.slab(ordinal) {
                for record in slab.drop_records() {
                    drops.push((*record.drop_id.as_bytes(), record.plaintext_len));
                }
            }
        }
        let image_bytes = source.len().unwrap_or(pos) as usize;
        let (blocks, global_cache) = open_blocks(cache, walk.image_digest, drops);

        Ok(LimnifsBackend {
            header: walk.header,
            blob: walk.blob,
            by_number: walk.by_number,
            by_dir_hash: walk.by_dir_hash,
            paths: walk.paths,
            root: walk.root,
            store: SlabServing::Paged(set),
            sections: walk.sections,
            slab_drop_counts,
            image_bytes,
            blocks,
            global_cache,
        })
    }

    /// The inode for a Backend-convention path, `ENOENT` when missing.
    fn inode_for(&self, path: &str) -> Result<&Inode, i32> {
        let number = if path.is_empty() {
            self.root
        } else {
            *self.paths.get(path).ok_or(libc::ENOENT)?
        };
        self.by_number
            .get(&number)
            .map(|&idx| &self.blob.inodes[idx])
            .ok_or_else(|| {
                tebako_log::log!(
                    tebako_log::Level::Trace,
                    "tfs",
                    "limnifs: dangling inode number {number} (EIO)"
                );
                libc::EIO
            })
    }

    /// Decode one window of a drop through the slab engine alone: the
    /// resident store's seekable path decodes only the covering
    /// container frames (limnifs#192); the paged set fetches the
    /// covering GROUPS through the byte source (digest-verified) and
    /// decodes the drop. Decode-side refusals (AEAD/dict/multi-window
    /// drops — the tebako writer path emits none of them) surface as
    /// `UnsupportedFeature` → ENOTSUP; a short fill is a broken
    /// cross-reference → EIO.
    fn decode_drop_window(
        &self,
        drop_id: &[u8; 32],
        start: usize,
        out: &mut [u8],
    ) -> Result<usize, i32> {
        let filled = self
            .store
            .decoded_range_into(drop_id, start as u64, out)
            // A slice references a drop no slab carries: a broken
            // cross-reference, i.e. corruption while serving.
            .ok_or(libc::EIO)?
            .map_err(|e| {
                tebako_log::log!(
                    tebako_log::Level::Trace,
                    "tfs",
                    "limnifs: drop decode refused: {e}"
                );
                serve_error(e)
            })?;
        if filled != out.len() {
            tebako_log::log!(
                tebako_log::Level::Trace,
                "tfs",
                "limnifs: drop window filled {filled} of {} bytes (EIO)",
                out.len()
            );
            return Err(libc::EIO);
        }
        Ok(filled)
    }

    /// The `[start, start + len)` window of one drop's plaintext: the
    /// decompressed-block cache (spec 20 §9) when it can hold the
    /// image — a hit is a slice of the resident block, a miss decodes
    /// the covering block once — else the slab engine directly (the
    /// same bytes, `decode_drop_window`'s window decode).
    fn drop_window(&self, drop_id: &[u8; 32], start: usize, len: usize) -> Result<Vec<u8>, i32> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let mut buf = vec![0u8; len];
        if let Some(blocks) = &self.blocks {
            let mut decode = |drop_off: usize, out: &mut [u8]| -> Result<usize, i32> {
                self.decode_drop_window(drop_id, drop_off, out)
            };
            if let ReadOutcome::Served(n) = blocks.read(drop_id, start, &mut buf, &mut decode)? {
                if n != len {
                    return Err(libc::EIO);
                }
                return Ok(buf);
            }
        }
        self.decode_drop_window(drop_id, start, &mut buf)?;
        Ok(buf)
    }

    /// The byte length a stat reports for a regular file's content
    /// handle: inline length for `InlineData` (`SharedInline` resolves
    /// to `InlineData` at parse), summed `SliceRef` spans for
    /// `SliceMap` (spec 20 §4).
    fn content_size(inode: &Inode) -> i64 {
        match &inode.content_handle {
            ContentHandle::InlineData(data) => data.len() as i64,
            ContentHandle::SliceMap(slices) => slices
                .iter()
                .map(|s| (s.file_byte_end - s.file_byte_start) as i64)
                .sum(),
            ContentHandle::Symlink(target) => target.len() as i64,
            ContentHandle::SharedInline(_) => 0, // unreachable post-parse (EIO on read)
            ContentHandle::Directory(_) | ContentHandle::Device(_) | ContentHandle::Pipe(_) => 0,
        }
    }
}

impl Backend for LimnifsBackend {
    fn name(&self) -> &'static std::ffi::CStr {
        c"LimniFS"
    }

    fn stat(&self, path: &str) -> Result<RawStat, i32> {
        let inode = self.inode_for(normalize(path))?;
        let entry_type = match inode.file_type() {
            limnifs_core::S_IFREG => EntryType::File,
            limnifs_core::S_IFDIR => EntryType::Directory,
            limnifs_core::S_IFLNK => EntryType::Symlink,
            _ => EntryType::Other,
        };
        Ok(RawStat {
            entry_type,
            perms: inode.mode & 0o7777,
            size: Self::content_size(inode),
            mtime: (inode.mtime_ns / NANOS_PER_SEC) as i64,
        })
    }

    fn pread(&self, path: &str, buf: &mut [u8], offset: u64) -> Result<usize, i32> {
        let inode = self.inode_for(normalize(path))?;
        match &inode.content_handle {
            // Inline drops: served straight from the metadata blob — no
            // slab access, no decompression (spec 20 §4).
            ContentHandle::InlineData(data) => {
                let size = data.len() as u64;
                if offset >= size || buf.is_empty() {
                    return Ok(0);
                }
                let want = std::cmp::min(buf.len() as u64, size - offset) as usize;
                buf[..want].copy_from_slice(&data[offset as usize..offset as usize + want]);
                Ok(want)
            }
            // Slab drops: only the drops intersecting the requested
            // window are materialized (spec 20 §4). Callers clamp to
            // EOF; short reads allowed.
            ContentHandle::SliceMap(slices) => {
                let size: u64 = slices
                    .iter()
                    .map(|s| s.file_byte_end - s.file_byte_start)
                    .sum();
                if offset >= size || buf.is_empty() {
                    return Ok(0);
                }
                let win_start = offset;
                let win_end = offset + std::cmp::min(buf.len() as u64, size - offset);
                let mut pos = win_start; // expected contiguous coverage start
                let mut done = 0usize;
                for slice in slices {
                    if slice.file_byte_end <= win_start {
                        continue;
                    }
                    if slice.file_byte_start >= win_end {
                        break;
                    }
                    let span = slice.file_byte_end - slice.file_byte_start;
                    if u64::from(slice.drop_byte_len) != span {
                        return Err(libc::EIO); // a partial-drop mapping we cannot serve
                    }
                    if slice.file_byte_start > pos {
                        return Err(libc::EIO); // a hole in the file's coverage
                    }
                    let lo = std::cmp::max(pos, slice.file_byte_start);
                    let hi = std::cmp::min(win_end, slice.file_byte_end);
                    if lo >= hi {
                        continue;
                    }
                    let ds =
                        (u64::from(slice.drop_byte_start) + (lo - slice.file_byte_start)) as usize;
                    let de =
                        (u64::from(slice.drop_byte_start) + (hi - slice.file_byte_start)) as usize;
                    let timing = crate::trace::timing_armed().then(std::time::Instant::now);
                    let window = self.drop_window(slice.drop_id.as_bytes(), ds, de - ds)?;
                    if let Some(t) = timing {
                        crate::metrics::record_decompress_path(
                            normalize(path),
                            1,
                            (de - ds) as u64,
                            t.elapsed().as_micros() as u64,
                        );
                    }
                    let at = (lo - win_start) as usize;
                    buf[at..at + (hi - lo) as usize].copy_from_slice(&window);
                    done += (hi - lo) as usize;
                    pos = hi;
                }
                Ok(done)
            }
            ContentHandle::SharedInline(_) => Err(libc::EIO), // unresolved shared table
            ContentHandle::Directory(_) => Err(libc::EISDIR),
            ContentHandle::Symlink(_) | ContentHandle::Device(_) | ContentHandle::Pipe(_) => {
                Err(libc::EINVAL)
            }
        }
    }

    fn read_dir(&self, path: &str) -> Result<Vec<RawDirEntry>, i32> {
        let inode = self.inode_for(normalize(path))?;
        let ContentHandle::Directory(hash) = &inode.content_handle else {
            return Err(libc::ENOTDIR);
        };
        let node = self
            .by_dir_hash
            .get(hash)
            .map(|&idx| &self.blob.dir_nodes[idx])
            .ok_or(libc::EIO)?;
        Ok(node
            .entries
            .iter()
            .map(|e| RawDirEntry {
                name: e.name.clone(),
                is_dir: e.entry_type == limnifs_core::directory_node::entry_type::DIRECTORY,
            })
            .collect())
    }

    fn read_link(&self, path: &str) -> Result<String, i32> {
        let inode = self.inode_for(normalize(path))?;
        match &inode.content_handle {
            ContentHandle::Symlink(target) => Ok(target.clone()),
            _ => Err(libc::EINVAL),
        }
    }

    fn image_info_json(&self) -> Option<String> {
        let mut json = format!(
            "{{\"format\":\"limnifs\",\"versions\":{{\"drop_store\":{},\"metadata\":{},\"manifest\":{}}},\"inode_count\":{},\"directory_count\":{},\"slab_count\":{},\"drop_count\":{},\"image_bytes\":{},\"sections\":[",
            self.header.drop_store_version,
            self.header.metadata_version,
            self.header.manifest_version,
            self.blob.inodes.len(),
            self.blob.dir_nodes.len(),
            self.store.slab_count(),
            self.store.drop_count(),
            self.image_bytes,
        );
        let mut first = true;
        for (name, size) in &self.sections {
            if !first {
                json.push(',');
            }
            first = false;
            json.push_str(&format!("{{\"type\":\"{name}\",\"size\":{size}}}"));
        }
        for (ordinal, drops) in self.slab_drop_counts.iter().enumerate() {
            json.push_str(&format!(
                ",{{\"type\":\"SLAB\",\"ordinal\":{ordinal},\"drops\":{drops}}}"
            ));
        }
        json.push_str("]}");
        Some(json)
    }
}

// ---------------------------------------------------------------------
// tests
// ---------------------------------------------------------------------

/// Golden fixtures are built IN-PROCESS with limnifs-write (never a
/// `limni` binary — invariant 1) in a tempdir, then mounted through the
/// backend and the mount constructors. The dwarfs backend is the parity
/// oracle (spec 20 §8): same tree in → same logical VFS answers out.
#[cfg(all(test, feature = "backend-limnifs"))]
mod tests {
    use super::*;
    use crate::backend::detect_format;
    use crate::backend::ImageFormat;

    /// Build the tebako single-file layout (module doc): the writer's
    /// manifest bytes verbatim + every slab appended in ordinal order.
    /// Dictionaries are disabled so the manifest section order is the
    /// fixed writer sequence the mount-open walk relies on.
    fn build_image(dir: &std::path::Path) -> Vec<u8> {
        let mut config = limnifs_write::WriteConfig::default_v0_1();
        config.dictionaries.enabled = false;
        let artifact =
            limnifs_write::write_directory_with_config(dir, &config).expect("write succeeds");
        assert!(
            artifact.metadata_sidecar.is_none(),
            "the fixture tree must keep its metadata inline"
        );
        let mut image = artifact.bytes;
        for slab in &artifact.slabs {
            image.extend_from_slice(&slab.bytes);
        }
        image
    }

    /// Deterministic 200_000-byte payload (multi-drop slab coverage).
    fn big_payload() -> Vec<u8> {
        (0..200_000u32)
            .map(|i| ((i.wrapping_mul(2654435761) >> 13) & 0xFF) as u8)
            .collect()
    }

    /// The fixture tree: an inline file, a nested inline file, and a
    /// slab-backed file (> 4096-byte inline threshold).
    fn fixture_tree() -> (tempfile::TempDir, Vec<u8>) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("hello.txt"), b"hello, limnifs\n").unwrap();
        std::fs::write(root.join("sub").join("nested.txt"), b"nested content here").unwrap();
        std::fs::write(root.join("big.bin"), big_payload()).unwrap();
        let image = build_image(root);
        (tmp, image)
    }

    // -----------------------------------------------------------------
    // Committed golden fixtures — the limnifs format-flip proofs
    // (limnifs#192; spec 20 §8). The 0.3.0 line replaced the image
    // format incompatibly WITHOUT a format-version bump: the
    // seekable-container layout IS the v1 format now, and readers on
    // the new line reject pre-flip bytes. There is no "v2" — the new
    // layout replaced the old as v1.
    //
    // - `limnifs-preflip.lmfs` — the PRE-FLIP layout, FROZEN (written by
    //   limnifs-write 0.2.64 with `WriteConfig::default_v0_1()` +
    //   dictionaries off; deterministic via GOLDEN_MTIME_SECS). It can
    //   no longer be regenerated — the pinned writer emits the v1
    //   format — so its generator is retired. The flip test below pins
    //   the fail-closed contract: the v1 reader refuses these bytes at
    //   mount-open with EINVAL, never a mis-read.
    // - `limnifs-slab-v1.lmfs` — THE v1 layout, regenerated with the
    //   pinned writer via:
    //     cargo test -p tfs write_slab_v1_golden_fixture -- --ignored
    //   and committed. Every future reader MUST mount it and answer
    //   identically.
    // -----------------------------------------------------------------

    /// Fixed mtime for the golden trees (2026-01-01T00:00:00Z) so the
    /// committed image bytes are deterministic.
    const GOLDEN_MTIME_SECS: u64 = 1_767_225_600;

    fn golden_mtime() -> std::time::SystemTime {
        std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(GOLDEN_MTIME_SECS)
    }

    const GOLDEN_FIXTURE_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/limnifs-slab-v1.lmfs"
    );

    /// Build the golden tree (same shape for both eras): an inline file,
    /// a nested inline file, a slab-backed file, mtimes pinned.
    fn golden_tree() -> tempfile::TempDir {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("hello.txt"), b"hello, limnifs\n").unwrap();
        std::fs::write(root.join("sub").join("nested.txt"), b"nested content here").unwrap();
        std::fs::write(root.join("big.bin"), big_payload()).unwrap();
        // Pin every mtime (the writer records the host file's real
        // mtime) so the image bytes are deterministic.
        for path in ["sub", "hello.txt", "sub/nested.txt", "big.bin"] {
            std::fs::File::open(root.join(path))
                .unwrap()
                .set_modified(golden_mtime())
                .unwrap();
        }
        tmp
    }

    /// Regenerate `tests/fixtures/limnifs-slab-v1.lmfs` with the pinned
    /// writer. Ignored by default — run explicitly (see above) and
    /// commit the result.
    #[test]
    #[ignore = "fixture generator — run explicitly"]
    fn write_slab_v1_golden_fixture() {
        let tmp = golden_tree();
        let image = build_image(tmp.path());
        std::fs::write(GOLDEN_FIXTURE_PATH, &image).unwrap();
        eprintln!("wrote {} bytes to {GOLDEN_FIXTURE_PATH}", image.len());
    }

    #[test]
    fn preflip_fixture_fails_closed_at_open() {
        // The flip contract (limnifs#192; spec 20 §8): pre-flip bytes
        // still DETECT as limnifs (the LMFS magic is unchanged), but
        // the v1 reader refuses them at mount-open — EINVAL, never a
        // mis-read. Verified against limnifs-core 0.2.65/0.3.0.
        let image: &[u8] = include_bytes!("../tests/fixtures/limnifs-preflip.lmfs");
        assert_eq!(detect_format(image), ImageFormat::Limnifs);
        assert_eq!(
            LimnifsBackend::from_image(image.to_vec()).unwrap_err(),
            libc::EINVAL,
            "pre-flip bytes must fail closed at mount-open"
        );
    }

    #[test]
    fn slab_v1_golden_fixture_mounts_and_answers() {
        // Runtime read (not `include_bytes!`): the fixture regenerates
        // with the pinned writer, and a compile-time include would make
        // the generator itself unbuildable on a missing/stale fixture.
        let image = std::fs::read(GOLDEN_FIXTURE_PATH).expect("committed v1 golden fixture");
        assert_eq!(detect_format(&image), ImageFormat::Limnifs);
        let backend = LimnifsBackend::from_image(image).expect("v1 golden mounts");
        assert_eq!(backend.name().to_str().unwrap(), "LimniFS");

        let mut root = backend.read_dir("").expect("root lists");
        root.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<(&str, bool)> = root.iter().map(|e| (e.name.as_str(), e.is_dir)).collect();
        assert_eq!(
            names,
            vec![("big.bin", false), ("hello.txt", false), ("sub", true)]
        );

        let hello = backend.stat("hello.txt").expect("file stats");
        assert_eq!(hello.entry_type, EntryType::File);
        assert_eq!(hello.perms, 0o644);
        assert_eq!(hello.size, 15);
        assert_eq!(hello.mtime, GOLDEN_MTIME_SECS as i64);
        let mut buf = [0u8; 15];
        assert_eq!(backend.pread("hello.txt", &mut buf, 0).unwrap(), 15);
        assert_eq!(&buf, b"hello, limnifs\n");

        let mut buf = [0u8; 19];
        assert_eq!(backend.pread("sub/nested.txt", &mut buf, 0).unwrap(), 19);
        assert_eq!(&buf, b"nested content here");

        let big = backend.stat("big.bin").expect("big stats");
        assert_eq!(big.size, 200_000);
        assert_eq!(big.mtime, GOLDEN_MTIME_SECS as i64);
        let want = big_payload();
        let mut got = vec![0u8; want.len()];
        let mut off = 0u64;
        while (off as usize) < want.len() {
            let n = backend
                .pread("big.bin", &mut got[off as usize..], off)
                .expect("read");
            assert!(n > 0);
            off += n as u64;
        }
        assert_eq!(got, want);
    }

    #[test]
    fn lmfs_magic_detects_limnifs() {
        let mut magic = [0u8; 512];
        magic[..4].copy_from_slice(b"LMFS");
        assert_eq!(detect_format(&magic), ImageFormat::Limnifs);
        // The other strong magics keep their answers (probe order
        // unchanged above limnifs).
        magic[..4].copy_from_slice(b"PK\x03\x04");
        assert_eq!(detect_format(&magic), ImageFormat::Zip);
        magic[..6].copy_from_slice(b"DWARFS");
        assert_eq!(detect_format(&magic), ImageFormat::Dwarfs);
        magic[..4].copy_from_slice(b"hsqs");
        assert_eq!(detect_format(&magic), ImageFormat::Squashfs);
        magic[..4].copy_from_slice(b"LMFS");
        // A slot STAMPED limnifs whose bytes are not limnifs mounts by
        // what the magic says — here the gzip tar envelope.
        magic[..4].copy_from_slice(&[0x1f, 0x8b, 8, 0]);
        assert_eq!(detect_format(&magic), ImageFormat::TarGz);
        magic[..4].copy_from_slice(b"\x28\xb5\x2f\xfd");
        assert_eq!(detect_format(&magic), ImageFormat::TarZst);
    }

    #[test]
    fn lim1_slab_magic_is_not_an_image_magic() {
        // `LIM1` is a section magic inside the image (spec 20 §3) —
        // detection must NOT claim it.
        let mut magic = [0u8; 512];
        magic[..4].copy_from_slice(b"LIM1");
        assert_eq!(detect_format(&magic), ImageFormat::Unknown);
    }

    #[test]
    fn stat_reports_types_perms_sizes_and_truncated_mtime() {
        let (tmp, image) = fixture_tree();
        let backend = LimnifsBackend::from_image(image).expect("mounts");
        assert_eq!(backend.name().to_str().unwrap(), "LimniFS");

        let root = backend.stat("").expect("root stats");
        assert_eq!(root.entry_type, EntryType::Directory);
        assert_eq!(root.perms, 0o755);

        let hello = backend.stat("hello.txt").expect("file stats");
        assert_eq!(hello.entry_type, EntryType::File);
        assert_eq!(hello.perms, 0o644);
        assert_eq!(hello.size, 15);
        // mtime truncation: limnifs mtime_ns → RawStat seconds (the
        // writer takes the host file's real mtime).
        let host_secs = std::fs::metadata(tmp.path().join("hello.txt"))
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(hello.mtime, host_secs as i64);

        let big = backend.stat("big.bin").expect("big stats");
        assert_eq!(big.entry_type, EntryType::File);
        assert_eq!(big.size, 200_000);

        let sub = backend.stat("sub").expect("dir stats");
        assert_eq!(sub.entry_type, EntryType::Directory);

        assert_eq!(backend.stat("nope").unwrap_err(), libc::ENOENT);
        assert_eq!(backend.stat("sub/nope").unwrap_err(), libc::ENOENT);
    }

    #[test]
    fn has_entry_or_children_is_the_stat_answer() {
        let (_tmp, image) = fixture_tree();
        let backend = LimnifsBackend::from_image(image).expect("mounts");
        assert!(backend.has_entry_or_children(""));
        assert!(backend.has_entry_or_children("sub"));
        assert!(backend.has_entry_or_children("hello.txt"));
        assert!(!backend.has_entry_or_children("nope"));
        assert!(!backend.has_entry_or_children("sub/nope"));
    }

    #[test]
    fn inline_only_tree_has_no_slab_at_all() {
        // A tree of small files produces NO slab: every read is served
        // straight from the metadata blob (spec 20 §4's zero-copy path).
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a.txt"), b"alpha").unwrap();
        std::fs::write(tmp.path().join("b.txt"), b"beta").unwrap();
        let backend = LimnifsBackend::from_image(build_image(tmp.path())).expect("mounts");
        assert_eq!(backend.store.drop_count(), 0);
        assert_eq!(backend.store.slab_count(), 0);
        let mut buf = [0u8; 8];
        assert_eq!(backend.pread("a.txt", &mut buf, 0).unwrap(), 5);
        assert_eq!(&buf[..5], b"alpha");
        assert_eq!(backend.pread("b.txt", &mut buf, 1).unwrap(), 3);
        assert_eq!(&buf[..3], b"eta");
    }

    #[test]
    fn pread_inline_drop_never_touches_the_slab() {
        let (_tmp, image) = fixture_tree();
        let backend = LimnifsBackend::from_image(image).expect("mounts");
        // Full read.
        let mut buf = [0u8; 64];
        let n = backend.pread("hello.txt", &mut buf, 0).unwrap();
        assert_eq!(&buf[..n], b"hello, limnifs\n");
        // Windowed read.
        let n = backend.pread("hello.txt", &mut buf, 7).unwrap();
        assert_eq!(&buf[..n], b"limnifs\n");
        // EOF clamping: offset at/past end reads 0.
        assert_eq!(backend.pread("hello.txt", &mut buf, 15).unwrap(), 0);
        assert_eq!(backend.pread("hello.txt", &mut buf, 4096).unwrap(), 0);
        // Short read at the tail.
        let n = backend.pread("hello.txt", &mut buf, 13).unwrap();
        assert_eq!(&buf[..n], b"s\n");
        // Errors: missing file, directory, empty buffer.
        assert_eq!(
            backend.pread("nope", &mut buf, 0).unwrap_err(),
            libc::ENOENT
        );
        assert_eq!(backend.pread("sub", &mut buf, 0).unwrap_err(), libc::EISDIR);
        assert_eq!(backend.pread("hello.txt", &mut [], 0).unwrap(), 0);
    }

    #[test]
    fn pread_slab_drop_materializes_per_window() {
        let (_tmp, image) = fixture_tree();
        let backend = LimnifsBackend::from_image(image).expect("mounts");
        assert!(
            backend.store.drop_count() > 0,
            "big.bin must be slab-backed"
        );
        let want = big_payload();

        // Whole-file read in one buffer.
        let mut buf = vec![0u8; want.len()];
        let n = backend.pread("big.bin", &mut buf, 0).unwrap();
        assert_eq!(n, want.len());
        assert_eq!(buf, want);

        // A middle window crossing chunk (drop) boundaries.
        let mut win = [0u8; 30_000];
        let n = backend.pread("big.bin", &mut win, 77_777).unwrap();
        assert_eq!(n, 30_000);
        assert_eq!(&win[..], &want[77_777..107_777]);

        // A tiny window inside one drop.
        let mut small = [0u8; 17];
        let n = backend.pread("big.bin", &mut small, 3).unwrap();
        assert_eq!(&small[..n], &want[3..20]);

        // Tail short read + EOF clamp.
        let mut tail = [0u8; 128];
        let n = backend.pread("big.bin", &mut tail, 199_950).unwrap();
        assert_eq!(n, 50);
        assert_eq!(&tail[..n], &want[199_950..]);
        assert_eq!(backend.pread("big.bin", &mut tail, 200_000).unwrap(), 0);
    }

    #[test]
    fn the_block_cache_collapses_repeated_reads_without_changing_a_byte() {
        // spec 20 §9 (tebako#1442): the decompressed-block cache sits
        // in front of the slab engine. A sweep fills blocks, the second
        // sweep is served as slices of them — no decode — and every
        // window is byte-identical to the direct (cache-off) path.
        let (_tmp, image) = fixture_tree();
        let want = big_payload();
        let on_cache = crate::block_cache::Config {
            max_bytes: 1 << 20,
            shared: false,
            disk: None,
            disk_max_bytes: 0,
        };
        let off_cache = crate::block_cache::Config {
            max_bytes: 0,
            ..on_cache.clone()
        };
        let cache = Arc::new(BlockCache::new(on_cache));
        let cached = LimnifsBackend::from_image_with_cache(image.clone(), Some(Arc::clone(&cache)))
            .expect("mounts");
        let direct = LimnifsBackend::from_image_with_cache(
            image,
            Some(Arc::new(BlockCache::new(off_cache))),
        )
        .expect("mounts");

        let sweep = |backend: &LimnifsBackend| {
            let mut acc = Vec::with_capacity(want.len());
            let mut buf = [0u8; 8192];
            let mut offset = 0u64;
            while (offset as usize) < want.len() {
                let n = backend.pread("big.bin", &mut buf, offset).expect("read");
                assert!(n > 0, "forward progress at {offset}");
                acc.extend_from_slice(&buf[..n]);
                offset += n as u64;
            }
            acc
        };

        assert_eq!(sweep(&direct), want, "the direct path is the oracle");
        assert_eq!(sweep(&cached), want, "the cache serves the same bytes");
        let first = cache.counters();
        assert!(first.decompressed > 0, "the first sweep decoded blocks");
        assert_eq!(first.misses, first.decompressed);

        assert_eq!(sweep(&cached), want, "the cached second sweep agrees");
        let second = cache.counters();
        assert_eq!(
            second.decompressed, first.decompressed,
            "the second sweep decoded nothing ({} → {})",
            first.decompressed, second.decompressed
        );
        assert!(second.hits > first.hits, "the second sweep hit the cache");
        assert_eq!(second.rejected, 0, "no block failed its digest");

        // Random windows straddling block and drop boundaries agree with
        // the direct path too (the slice arithmetic is exact).
        for &(off, len) in &[
            (0usize, 1usize),
            (4095, 4097),
            (77_777, 30_000),
            (199_950, 128),
        ] {
            let mut a = vec![0u8; len];
            let mut b = vec![0u8; len];
            let na = cached.pread("big.bin", &mut a, off as u64).unwrap();
            let nb = direct.pread("big.bin", &mut b, off as u64).unwrap();
            assert_eq!(na, nb, "same read length at {off}");
            assert_eq!(a[..na], b[..nb], "same bytes at {off}");
        }
    }

    #[test]
    fn sequential_chunked_reads_decode_each_drop_once() {
        // tebako#464: the dlmap extraction reads a file in 8 KiB windows.
        // The cached slab store (limnifs#192) must collapse the
        // per-window decodes to one per DISTINCT drop — before it, a
        // 19.5 MiB shim read that way ran ~48 GiB of lz4 work (~19 s,
        // the reported ~1 MiB/s).
        let (_tmp, image) = fixture_tree();
        let backend = LimnifsBackend::from_image(image).expect("mounts");
        let want = big_payload();

        let mut acc = Vec::with_capacity(want.len());
        let mut buf = [0u8; 8192];
        let mut offset = 0u64;
        while (offset as usize) < want.len() {
            let n = backend.pread("big.bin", &mut buf, offset).expect("read");
            assert!(n > 0, "forward progress at {offset}");
            acc.extend_from_slice(&buf[..n]);
            offset += n as u64;
        }
        assert_eq!(acc, want, "the cache serves the same bytes");

        let inode = backend.inode_for("big.bin").expect("statted above");
        let ContentHandle::SliceMap(slices) = &inode.content_handle else {
            panic!("big.bin must be slab-backed");
        };
        let distinct = slices
            .iter()
            .map(|s| *s.drop_id.as_bytes())
            .collect::<std::collections::BTreeSet<_>>()
            .len();
        let stats = backend
            .store
            .cache_stats()
            .expect("the resident engine caches");
        assert!(
            stats.misses as usize <= 2 * distinct,
            "bounded decode work: {} cache misses for {distinct} distinct drops — the regression class is one miss per 8 KiB window (25)",
            stats.misses
        );
        // A re-read never re-decodes: every window lands on a cached
        // drop (the 64 MiB budget holds this fixture's whole file) —
        // served by the decompressed-block cache in front (spec 20
        // §11) or, on the direct path, by the limnifs-core SIEVE cache.
        let mut offset = 0u64;
        while (offset as usize) < want.len() {
            let n = backend.pread("big.bin", &mut buf, offset).expect("re-read");
            assert!(n > 0, "forward progress at {offset}");
            offset += n as u64;
        }
        let after = backend
            .store
            .cache_stats()
            .expect("the resident engine caches");
        assert_eq!(
            after.misses, stats.misses,
            "the second sweep decoded no drop again (misses {} → {})",
            stats.misses, after.misses
        );
        assert!(
            after.hits > 0 || crate::block_cache::counters().hits > 0,
            "the second sweep was served from a cache (limnifs-core hits {}, block cache hits {})",
            after.hits,
            crate::block_cache::counters().hits
        );
    }

    #[test]
    fn windowed_reads_of_a_seekable_drop_decode_only_covering_frames() {
        // The limnifs#192 seekable container: a drop above the 1 MiB
        // emission threshold is a sequence of independent 256 KiB frames
        // with an LMSK footer. A small window must decode ~1 frame, not
        // the whole drop — tebako#464's actual fix. This pins the
        // READER side: foreign images carry containers and the backend
        // must serve them bounded and byte-exact. (The fixture forces
        // the whole-file path for a deterministic single drop; tebako's
        // own writer recipe also emits containers since limnifs 0.3.1 —
        // the chunk path flags chunks ≥ 256 KiB, limnifs#195 fixed.)
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        // 3 MiB, COMPRESSIBLE, and below the 4 MiB max_drop_size so the
        // categorizer path emits one whole-file drop.
        let mut want: Vec<u8> = (0..3 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
        // ELF64 x86_64 header plus the live `.bin` config entry below:
        // limnifs ≥ 0.3.1 evaluates config categorizers ahead of the
        // static registry (limnifs#196 fixed), so the entry claims the
        // file and routes it to one whole-file lz4 drop — a seekable
        // codec, hence a container. The ELF magic stays as a
        // belt-and-braces static-registry claim.
        want[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
        want[4] = 2; // EI_CLASS = ELFCLASS64
        want[5] = 1; // EI_DATA = ELFDATA2LSB
        want[18..20].copy_from_slice(&0x3Eu16.to_le_bytes()); // e_machine = x86_64
        std::fs::write(root.join("large.bin"), &want).unwrap();
        let mut config = limnifs_write::WriteConfig::default_v0_1();
        config.dictionaries.enabled = false;
        config
            .categorizers
            .push(limnifs_write::config::CategorizerConfig {
                name: "bin-whole-file".to_string(),
                extensions: vec!["bin".to_string()],
                magic_bytes: Vec::new(),
                codec: "lz4".to_string(),
                max_size: None,
                enabled: true,
            });
        let artifact =
            limnifs_write::write_directory_with_config(root, &config).expect("write succeeds");
        assert!(
            artifact.metadata_sidecar.is_none(),
            "the fixture tree must keep its metadata inline"
        );
        let mut image = artifact.bytes;
        for slab in &artifact.slabs {
            image.extend_from_slice(&slab.bytes);
        }
        let backend = LimnifsBackend::from_image(image).expect("mounts");

        let frames_before = limnifs_core::seekable::frames_decoded();
        let mut buf = [0u8; 8192];
        let n = backend
            .pread("large.bin", &mut buf, 1_500_000)
            .expect("read");
        assert_eq!(&buf[..n], &want[1_500_000..1_500_000 + n]);
        let frames_one_window = limnifs_core::seekable::frames_decoded() - frames_before;

        // A second, adjacent window (same 256 KiB frame) must be a
        // frame-cache hit: zero new decodes.
        let n2 = backend
            .pread("large.bin", &mut buf, 1_500_000 + 4096)
            .expect("read");
        assert_eq!(&buf[..n2], &want[1_504_096..1_504_096 + n2]);
        let frames_two_windows = limnifs_core::seekable::frames_decoded() - frames_before;

        let total_frames = 3 * 1024 * 1024 / (256 * 1024); // 12 if one drop
        assert!(
            frames_one_window >= 1,
            "the fixture must exercise the seekable path (a 3 MiB whole-file drop on a seekable codec emits a container)"
        );
        assert!(
            frames_one_window <= 2,
            "one 8 KiB window decoded {frames_one_window} frames — the whole-drop decode would be ~{total_frames}"
        );
        assert_eq!(
            frames_two_windows, frames_one_window,
            "the adjacent window hit the frame cache"
        );
    }

    #[test]
    fn read_dir_lists_direct_children_only() {
        let (_tmp, image) = fixture_tree();
        let backend = LimnifsBackend::from_image(image).expect("mounts");

        let mut root = backend.read_dir("").expect("root lists");
        root.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<(&str, bool)> = root.iter().map(|e| (e.name.as_str(), e.is_dir)).collect();
        assert_eq!(
            names,
            vec![("big.bin", false), ("hello.txt", false), ("sub", true)]
        );
        // No `.`/`..`, and the nested file is not a direct child.
        assert!(!root.iter().any(|e| e.name == "." || e.name == ".."));
        assert!(!root.iter().any(|e| e.name == "nested.txt"));

        let sub = backend.read_dir("sub").expect("sub lists");
        assert_eq!(sub.len(), 1);
        assert_eq!(sub[0].name, "nested.txt");
        assert!(!sub[0].is_dir);

        assert_eq!(backend.read_dir("hello.txt").unwrap_err(), libc::ENOTDIR);
        assert_eq!(backend.read_dir("nope").unwrap_err(), libc::ENOENT);
    }

    #[test]
    fn nested_paths_resolve_through_the_tree() {
        let (_tmp, image) = fixture_tree();
        let backend = LimnifsBackend::from_image(image).expect("mounts");
        let st = backend.stat("sub/nested.txt").expect("nested stats");
        assert_eq!(st.entry_type, EntryType::File);
        assert_eq!(st.size, 19);
        let mut buf = [0u8; 32];
        let n = backend.pread("sub/nested.txt", &mut buf, 0).unwrap();
        assert_eq!(&buf[..n], b"nested content here");
        // Leading-slash tolerance (the mount layer strips, the backend
        // normalizes regardless).
        let n = backend.pread("/sub/nested.txt", &mut buf, 7).unwrap();
        assert_eq!(&buf[..n], b"content here");
    }

    #[test]
    fn symlink_inodes_read_link() {
        let image = symlink_image();
        let backend = LimnifsBackend::from_image(image).expect("mounts");

        let st = backend.stat("link").expect("symlink stats");
        assert_eq!(st.entry_type, EntryType::Symlink);
        assert_eq!(backend.read_link("link").unwrap(), "a.txt");
        assert_eq!(backend.read_link("a.txt").unwrap_err(), libc::EINVAL);
        assert_eq!(backend.read_link("nope").unwrap_err(), libc::ENOENT);
        let mut buf = [0u8; 8];
        assert_eq!(
            backend.pread("link", &mut buf, 0).unwrap_err(),
            libc::EINVAL
        );
    }

    #[test]
    fn corrupt_metadata_checksum_is_einvl_at_open() {
        let (_tmp, mut image) = fixture_tree();
        // Flip the inline metadata blob's last wire byte (a hash
        // mismatch when the blob is stored, a decode failure when it
        // is compressed — Corrupt at mount-open either way → EINVAL).
        let at = metadata_blob_wire_end(&image) - 1;
        image[at] ^= 0xFF;
        assert_eq!(LimnifsBackend::from_image(image).unwrap_err(), libc::EINVAL);
    }

    #[test]
    fn truncated_image_is_einvl_at_open() {
        let (_tmp, image) = fixture_tree();
        let short = image[..image.len() / 2].to_vec();
        assert_eq!(LimnifsBackend::from_image(short).unwrap_err(), libc::EINVAL);
        let empty: Vec<u8> = Vec::new();
        assert_eq!(LimnifsBackend::from_image(empty).unwrap_err(), libc::EINVAL);
    }

    #[test]
    fn trailing_garbage_is_einvl_at_open() {
        let (_tmp, mut image) = fixture_tree();
        image.extend_from_slice(b"garbage");
        assert_eq!(LimnifsBackend::from_image(image).unwrap_err(), libc::EINVAL);
    }

    #[test]
    fn required_feature_flag_is_enotsup_at_open() {
        let (_tmp, mut image) = fixture_tree();
        // The feature-flags section follows the 16-byte header:
        // version(1) + count(4). Declare one required flag.
        image[16] = 1; // section version
        image[17..21].copy_from_slice(&1u32.to_le_bytes());
        let flag = [0x20, 0x00, 0x01]; // id 0x0020, required
        image.splice(21..21, flag);
        assert_eq!(
            LimnifsBackend::from_image(image).unwrap_err(),
            libc::ENOTSUP
        );
    }

    #[test]
    fn external_metadata_locator_is_enotsup_at_open() {
        // A stock limnifs manifest whose metadata is a `file:` sidecar
        // cannot be a tebako payload (one file, byte-identical) — the
        // mount refuses by name, never a silent re-route.
        let image = external_metadata_image();
        assert_eq!(
            LimnifsBackend::from_image(image).unwrap_err(),
            libc::ENOTSUP
        );
    }

    #[test]
    fn image_info_json_reports_sections_and_counts() {
        let (_tmp, image) = fixture_tree();
        let image_len = image.len();
        let backend = LimnifsBackend::from_image(image).expect("mounts");
        let json = backend.image_info_json().expect("limnifs has a surface");
        assert!(json.contains("\"format\":\"limnifs\""), "{json}");
        assert!(json.contains("\"inode_count\":5"), "{json}");
        assert!(json.contains("\"slab_count\":1"), "{json}");
        assert!(
            json.contains(&format!("\"image_bytes\":{image_len}")),
            "{json}"
        );
        assert!(json.contains("METADATA_REFERENCE"), "{json}");
        assert!(json.contains("\"type\":\"SLAB\""), "{json}");
    }

    #[test]
    fn mounts_through_the_three_mount_constructors() {
        let (_tmp, image) = fixture_tree();

        // Memory.
        let mount = crate::mount::build_from_memory(&image, "/mnt").expect("memory mount");
        let st = mount.backend.stat("hello.txt").expect("stats");
        assert_eq!(st.size, 15);

        // Whole file.
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("fs.tfs");
        std::fs::write(&path, &image).unwrap();
        let mount =
            crate::mount::build_from_file(&path.to_string_lossy(), "/mnt").expect("file mount");
        assert_eq!(mount.backend.name().to_str().unwrap(), "LimniFS");

        // File region (the image embedded after a 4 KiB prefix — the
        // tpkg slot shape).
        let mut packaged = vec![0x5Au8; 4096];
        packaged.extend_from_slice(&image);
        let pkg_path = tmp.path().join("pkg.bin");
        std::fs::write(&pkg_path, &packaged).unwrap();
        let mount = crate::mount::build_from_file_at(
            &pkg_path.to_string_lossy(),
            4096,
            image.len() as u64,
            "/mnt",
        )
        .expect("region mount");
        let mut buf = [0u8; 16];
        let n = mount.backend.pread("hello.txt", &mut buf, 0).unwrap();
        assert_eq!(&buf[..n], b"hello, limnifs\n");
    }

    // ---------------------------------------------------------------
    // fixture encoders (mirroring limnifs-core's own test encoders)
    // ---------------------------------------------------------------

    /// The inline metadata blob's wire end (one past its last byte),
    /// walked with the real parsers. The blob is the reference section's
    /// trailing field, so this is inside it for any non-empty blob.
    fn metadata_blob_wire_end(image: &[u8]) -> usize {
        let mut cursor = ManifestCursor::new(image);
        let _ = parse_manifest_header(&mut cursor).unwrap();
        let _ = parse_feature_flags_section(&mut cursor).unwrap();
        let reference = parse_metadata_reference_with_ceilings(
            &mut cursor,
            DEFAULT_LOCATOR_MAX_URI_BYTES,
            crate::LIMNIFS_INLINE_METADATA_MAX_BYTES,
        )
        .unwrap();
        assert!(reference.is_inlined());
        cursor.position()
    }

    fn encode_inode(number: u64, mode: u32, mtime_ns: u64, flags: u8, body: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&number.to_le_bytes());
        bytes.extend_from_slice(&mode.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes()); // uid
        bytes.extend_from_slice(&0u32.to_le_bytes()); // gid
        bytes.extend_from_slice(&mtime_ns.to_le_bytes());
        bytes.extend_from_slice(&mtime_ns.to_le_bytes()); // ctime
        bytes.extend_from_slice(&1u32.to_le_bytes()); // nlink
        bytes.push(flags);
        bytes.extend_from_slice(body);
        bytes
    }

    fn encode_dir_node(entries: &[(&str, u64, u8)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.push(1u8); // DIRECTORY_NODE_VERSION
        bytes.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for (name, number, ty) in entries {
            bytes.extend_from_slice(&(name.len() as u32).to_le_bytes());
            bytes.extend_from_slice(name.as_bytes());
            bytes.extend_from_slice(&number.to_le_bytes());
            bytes.push(*ty);
        }
        bytes
    }

    /// Assemble a minimal manifest (header + empty flags + inline
    /// metadata reference v1 + empty slab index + the mandatory single
    /// build history entry) around a hand-built metadata blob.
    fn assemble_manifest(blob: &[u8]) -> Vec<u8> {
        let mut image = Vec::new();
        image.extend_from_slice(&ManifestHeader::current().to_bytes());
        image.push(1u8); // feature flags section version
        image.extend_from_slice(&0u32.to_le_bytes());
        image.push(1u8); // metadata_reference section version 1
        image.extend_from_slice(&limnifs_core::hash_section(blob));
        image.extend_from_slice(&0u32.to_le_bytes()); // no locators
        image.extend_from_slice(&(blob.len() as u32).to_le_bytes());
        image.extend_from_slice(blob);
        image.push(1u8); // slab_index section version
        image.extend_from_slice(&0u32.to_le_bytes());
        append_build_history(&mut image);
        image
    }

    /// The writer's mandatory history section: version 1, one build
    /// entry (op 0x01, zero epoch, no inputs, no params) — an empty
    /// history is Corrupt ("every image has a build entry").
    fn append_build_history(image: &mut Vec<u8>) {
        image.push(1u8); // history section version
        image.extend_from_slice(&1u32.to_le_bytes());
        image.push(0x01); // build op
        image.extend_from_slice(&0u64.to_le_bytes());
        image.extend_from_slice(&0u32.to_le_bytes());
        image.extend_from_slice(&0u32.to_le_bytes());
    }

    /// An image with one inline file and one symlink at the root —
    /// hand-encoded because limnifs-write v0.2 does not walk symlinks.
    fn symlink_image() -> Vec<u8> {
        const S_IFREG: u32 = 0o100_000;
        const S_IFDIR: u32 = 0o040_000;
        const S_IFLNK: u32 = 0o120_000;
        const INLINE: u8 = 0x04; // INODE_FLAG_INLINE_DATA

        let file_body: Vec<u8> = {
            let mut b = (5u32).to_le_bytes().to_vec();
            b.extend_from_slice(b"data!");
            b
        };
        let link_body: Vec<u8> = {
            let mut b = (5u32).to_le_bytes().to_vec();
            b.extend_from_slice(b"a.txt");
            b
        };
        let node = encode_dir_node(&[("a.txt", 2, 0x01), ("link", 3, 0x03)]);
        let node_hash = limnifs_core::metadata::dir_node_hash(&[
            limnifs_core::DirEntry {
                name: "a.txt".to_string(),
                inode_number: 2,
                entry_type: 0x01,
            },
            limnifs_core::DirEntry {
                name: "link".to_string(),
                inode_number: 3,
                entry_type: 0x03,
            },
        ]);

        let mut blob = Vec::new();
        blob.extend_from_slice(&3u32.to_le_bytes());
        blob.extend_from_slice(&encode_inode(1, S_IFDIR | 0o755, 0, 0, &node_hash));
        blob.extend_from_slice(&encode_inode(2, S_IFREG | 0o644, 0, INLINE, &file_body));
        blob.extend_from_slice(&encode_inode(3, S_IFLNK | 0o777, 0, 0, &link_body));
        blob.extend_from_slice(&1u32.to_le_bytes());
        blob.extend_from_slice(&node);
        assemble_manifest(&blob)
    }

    /// A manifest whose metadata lives behind a `file:` locator.
    fn external_metadata_image() -> Vec<u8> {
        let blob: Vec<u8> = vec![0, 0, 0, 0, 0, 0, 0, 0]; // empty blob (unused)
        let mut image = Vec::new();
        image.extend_from_slice(&ManifestHeader::current().to_bytes());
        image.push(1u8);
        image.extend_from_slice(&0u32.to_le_bytes());
        image.push(1u8); // metadata_reference v1
        image.extend_from_slice(&limnifs_core::hash_section(&blob));
        image.extend_from_slice(&1u32.to_le_bytes()); // one locator
        let uri = b"file:metadata.bin";
        image.extend_from_slice(&(uri.len() as u32).to_le_bytes());
        image.extend_from_slice(uri);
        image.extend_from_slice(&0u32.to_le_bytes()); // no inline data
        image.push(1u8); // slab_index
        image.extend_from_slice(&0u32.to_le_bytes());
        append_build_history(&mut image);
        image
    }
}
