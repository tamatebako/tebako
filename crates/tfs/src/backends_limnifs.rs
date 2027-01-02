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
//! slab-ordinal order, and — the product's own section (spec 20 §10) —
//! the optional **path-index side table** (`TPIDX01`) appended after the
//! last slab:
//!
//! ```text
//! [manifest header][feature flags][metadata_reference][slab_index]
//! [history][slab 0 (LIM1…)][slab 1 (LIM1…)]…[path index (TPIDX01…)]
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
//! ## The path index (spec 20 §10)
//!
//! When the image carries the `TPIDX01` side table ([`crate::path_index`]),
//! mount-open probes the baked hash table instead of walking the
//! directory tree: `stat`/`pread` resolve by one FNV-1a probe to the
//! inode's position in the metadata blob, `readdir` reads the entry's
//! child list from the same table, and the mount builds no `path ->
//! inode` map (no per-entry allocation, tebako#1057's open-time walk
//! becomes a press-time cost). Images WITHOUT the section — every
//! pre-index press and every foreign limnifs image — keep the walk,
//! byte-for-byte the old behaviour. The index also carries the
//! page-aligned extent records the POSIX map tier maps directly (spec
//! 20 §10.3).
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
//! misses → `ENOENT`. A path index that disagrees with the metadata
//! blob, fails its checksum, or carries an unknown version fails closed
//! at mount-open (EINVAL / ENOTSUP) — never a silent walk behind a
//! broken table.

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
    SlabView, DEFAULT_LOCATOR_MAX_URI_BYTES, SLAB_HEADER_LEN,
};
#[cfg(feature = "backend-remote")]
use limnifs_core::{PagedSlabSet, PositionedReader};

use crate::backend::{Backend, EntryType, MapExtent, PathIndexInfo, RawDirEntry, RawStat};
use crate::block_cache::{self, BlockCache, ImageCache, ReadOutcome};
use crate::path_index::{self, ExtentSource, IndexChildInput, IndexEntryInput, PathIndex};
#[cfg(feature = "backend-remote")]
use crate::source::{read_exact_at, ByteSource};

/// The slab section magic (`LIM1`) — a section marker inside the
/// image, checked at the slab-region boundary (spec 20 §3).
const SLAB_MAGIC: &[u8; 4] = b"LIM1";

/// Nanoseconds per second, for the `mtime_ns` → `RawStat` seconds
/// truncation (spec 20 §8).
const NANOS_PER_SEC: u64 = 1_000_000_000;

/// The smallest file `--align-extents` copies into the aligned extent
/// blob (4 KiB — one x86 page; smaller files are inlined by the writer's
/// own 4 KiB inline threshold or cheap to materialize). The copy itself
/// is placed at a [`path_index::PATH_INDEX_ALIGN`] boundary.
const ALIGNED_COPY_MIN_BYTES: u64 = 4096;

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

/// How the backend resolves a path to its inode (spec 20 §10): the baked
/// index when the image carries one, the metadata-tree walk otherwise.
enum Lookup {
    /// Indexed image: one hash probe over the side table.
    Index(PathIndex),
    /// Pre-index / foreign image: the walk's open-time maps (tebako#1057).
    Walk {
        /// Inode number → `blob.inodes` index (first occurrence wins).
        by_number: HashMap<u64, usize>,
        /// Directory-node hash → `blob.dir_nodes` index (first occurrence
        /// wins).
        by_dir_hash: HashMap<[u8; 32], usize>,
        /// Path → inode number.
        paths: HashMap<String, u64>,
    },
}

/// Build the walk's open-time lookup maps from the parsed metadata blob
/// (the pre-index path; unchanged from tebako#1057).
fn build_walk_lookup(blob: &MetadataBlob, root: u64) -> Lookup {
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
    Lookup::Walk {
        by_number,
        by_dir_hash,
        paths,
    }
}

/// A mounted LimniFS image.
pub struct LimnifsBackend {
    /// Parsed manifest header (versions for the info surface).
    header: ManifestHeader,
    /// The parsed metadata blob (inodes + directory nodes).
    blob: MetadataBlob,
    /// Path resolution: the baked index or the walk's maps.
    lookup: Lookup,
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
            .field("path_index", &matches!(self.lookup, Lookup::Index(_)))
            .finish_non_exhaustive()
    }
}

/// The teardown counters (spec 20 §10): an unmount of a backend that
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
///   and the sourced open ([`LimnifsBackend::from_source`], spec 39 §2),
///   and by the press-time index builder ([`attach_path_index`]).
struct PrefixWalk {
    /// The parsed manifest header.
    header: ManifestHeader,
    /// The parsed metadata blob (inodes + directory nodes).
    blob: MetadataBlob,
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

/// One appended slab's `[start, end)` image span.
type SlabSpan = (usize, usize);

/// Validate the appended slab region against `slab_index` and return
/// each slab's `[start, end)` image span plus its drop-record count
/// (spec 20 §4: magic, seal state, ordinal match, `total_length` in
/// bounds — the errors the adapter refuses by name).
fn slab_spans(
    data: &[u8],
    slabs_start: usize,
    slab_index: &SlabIndex,
) -> Result<(Vec<SlabSpan>, Vec<usize>), i32> {
    let mut spans: Vec<SlabSpan> = Vec::with_capacity(slab_index.len());
    let mut drop_counts: Vec<usize> = Vec::with_capacity(slab_index.len());
    let mut pos = slabs_start;
    if slab_index.is_empty() {
        return Ok((spans, drop_counts));
    }
    for entry in &slab_index.entries {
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
        let mut slab_cursor = ManifestCursor::at_start(data, pos).map_err(open_error)?;
        let slab_header = parse_slab_header(&mut slab_cursor).map_err(open_error)?;
        if slab_header.is_sealed() {
            return Err(unsupported(
                "AEAD-sealed slab (tebako-side encryption stays the ENC transform)".to_string(),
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
        drop_counts.push(view.drop_records().len());
        spans.push((pos, end));
        pos = end;
    }
    Ok((spans, drop_counts))
}

/// The trailing section after the last slab (spec 20 §10): `Ok((None, 0))`
/// when the image ends exactly at `pos`, `Ok((Some(index), len))` for a
/// valid path-index section, `Err(EINVAL)` for anything else (bytes that
/// are not the section magic stay the limnifs reader's own trailing-bytes
/// corruption).
fn trailing_path_index(data: &[u8], pos: usize) -> Result<(Option<PathIndex>, usize), i32> {
    if pos == data.len() {
        return Ok((None, 0));
    }
    let remaining = data.len() - pos;
    if remaining >= path_index::PATH_INDEX_MAGIC.len()
        && &data[pos..pos + path_index::PATH_INDEX_MAGIC.len()] == path_index::PATH_INDEX_MAGIC
    {
        let index = PathIndex::parse(&data[pos..], pos as u64)?;
        return Ok((Some(index), remaining));
    }
    Err(open_error(CoreError::Corrupt {
        reason: format!("{remaining} trailing bytes after the last appended slab"),
    }))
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
            // A slab-less (inline-only) image: the trailing section
            // check below still applies.
        } else {
            let mut spans_pos = walk.slabs_start;
            for entry in &walk.slab_index.entries {
                if data.len() < spans_pos.saturating_add(SLAB_HEADER_LEN)
                    || &data[spans_pos..spans_pos.saturating_add(4)] != SLAB_MAGIC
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
                let mut slab_cursor =
                    ManifestCursor::at_start(&data, spans_pos).map_err(open_error)?;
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
                let Some(end) = spans_pos.checked_add(total) else {
                    return Err(libc::EINVAL);
                };
                if end > data.len() {
                    return Err(open_error(CoreError::TooShort {
                        have: data.len() - spans_pos,
                        need: total,
                    }));
                }
                let view = parse_slab(&data[spans_pos..end]).map_err(open_error)?;
                slab_drop_counts.push(view.drop_records().len());
                for record in view.drop_records() {
                    drops.push((*record.drop_id.as_bytes(), record.plaintext_len));
                }
                // The slab region moves into the slab store (owned — the
                // mount sources all arrive as one in-memory image, so the
                // store's `Memory` source is a same-size move, and the
                // image Vec itself is dropped at the end of open).
                sources.push(SlabSource::Memory(data[spans_pos..end].to_vec()));
                spans_pos = end;
            }
            pos = spans_pos;
        }

        // The trailing path-index side table (spec 20 §10).
        let (index, index_section_len) = trailing_path_index(&data, pos)?;
        let mut sections = walk.sections;
        let lookup = match index {
            Some(index) => {
                if index.inode_count() != walk.blob.inodes.len() as u64
                    || index.root_inode() != walk.root
                    || index.lookup("").is_none()
                {
                    return Err(open_error(CoreError::Corrupt {
                        reason: "the path index disagrees with the metadata blob".to_string(),
                    }));
                }
                sections.push(("PATH_INDEX", index_section_len));
                Lookup::Index(index)
            }
            None => build_walk_lookup(&walk.blob, walk.root),
        };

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
            lookup,
            root: walk.root,
            store: SlabServing::Cached(Box::new(store)),
            sections,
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
    /// image ever published opens this way. A trailing path-index
    /// section (spec 20 §10) is tolerated and skipped: the sourced open
    /// resolves paths by the walk (the index is a resident-open
    /// optimization; the lazy source's byte budget is the law here).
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
        // The trailing-garbage check (the resident open's law): an empty
        // probe is the clean end; the path-index section magic is
        // tolerated (the index is not read through the lazy source).
        let tail = source
            .read_at(pos, path_index::PATH_INDEX_MAGIC.len())
            .map_err(source_error)?;
        if !tail.is_empty() && tail != path_index::PATH_INDEX_MAGIC.as_slice() {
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
        let lookup = build_walk_lookup(&walk.blob, walk.root);

        Ok(LimnifsBackend {
            header: walk.header,
            blob: walk.blob,
            lookup,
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
        let path = normalize(path);
        match &self.lookup {
            Lookup::Index(index) => {
                let entry = index.lookup(path).ok_or(libc::ENOENT)?;
                let idx = entry.inode_index() as usize;
                let inode = self.blob.inodes.get(idx).ok_or_else(|| {
                    tebako_log::log!(
                        tebako_log::Level::Trace,
                        "tfs",
                        "limnifs: path index entry '{path}' points past the inode array (EIO)"
                    );
                    libc::EIO
                })?;
                // The index's inode number must agree with the blob's
                // record — a disagreeing table is a broken cross-reference.
                if inode.number != entry.inode_number() {
                    tebako_log::log!(
                        tebako_log::Level::Trace,
                        "tfs",
                        "limnifs: path index entry '{path}' names inode {} but inode {idx} is {} (EIO)",
                        entry.inode_number(),
                        inode.number
                    );
                    return Err(libc::EIO);
                }
                Ok(inode)
            }
            Lookup::Walk {
                by_number, paths, ..
            } => {
                let number = if path.is_empty() {
                    self.root
                } else {
                    *paths.get(path).ok_or(libc::ENOENT)?
                };
                by_number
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
        }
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
        let path = normalize(path);
        if let Lookup::Index(index) = &self.lookup {
            let entry = index.lookup(path).ok_or(libc::ENOENT)?;
            if !entry.is_dir() {
                return Err(libc::ENOTDIR);
            }
            return Ok(entry
                .children()
                .into_iter()
                .map(|c| RawDirEntry {
                    name: c.name.to_string(),
                    is_dir: c.is_dir,
                })
                .collect());
        }
        let inode = self.inode_for(path)?;
        let ContentHandle::Directory(hash) = &inode.content_handle else {
            return Err(libc::ENOTDIR);
        };
        let Lookup::Walk { by_dir_hash, .. } = &self.lookup else {
            unreachable!("the index arm returned above");
        };
        let node = by_dir_hash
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

    fn path_index_info(&self) -> Option<PathIndexInfo> {
        match &self.lookup {
            Lookup::Index(index) => Some(PathIndexInfo {
                entries: index.entry_count(),
                children: index.child_count(),
                extents: index.extent_count(),
                bytes: index.table_bytes(),
            }),
            Lookup::Walk { .. } => None,
        }
    }

    fn map_extent(&self, path: &str) -> Option<MapExtent> {
        let path = normalize(path);
        let Lookup::Index(index) = &self.lookup else {
            return None; // pre-index image: the walk has no extent records
        };
        let entry = index.lookup(path)?;
        let Some((offset, len)) = entry.extent() else {
            tebako_log::log!(
                tebako_log::Level::Trace,
                "tfs",
                "limnifs: map tier unavailable for '{path}': no page-aligned extent (the image was pressed without --align-extents, or the content is inlined/compressed)"
            );
            return None;
        };
        if offset % path_index::PATH_INDEX_ALIGN != 0 || len == 0 {
            return None;
        }
        let inode = self.blob.inodes.get(entry.inode_index() as usize)?;
        if !inode.is_regular() || Self::content_size(inode).max(0) as u64 != len {
            return None;
        }
        Some(MapExtent { offset, len })
    }

    fn image_info_json(&self) -> Option<String> {
        let index = match &self.lookup {
            Lookup::Index(index) => format!(
                "{{\"present\":true,\"entries\":{},\"children\":{},\"extents\":{},\"bytes\":{}}}",
                index.entry_count(),
                index.child_count(),
                index.extent_count(),
                index.table_bytes()
            ),
            Lookup::Walk { .. } => "{\"present\":false}".to_string(),
        };
        let mut json = format!(
            "{{\"format\":\"limnifs\",\"versions\":{{\"drop_store\":{},\"metadata\":{},\"manifest\":{}}},\"inode_count\":{},\"directory_count\":{},\"slab_count\":{},\"drop_count\":{},\"image_bytes\":{},\"path_index\":{},\"sections\":[",
            self.header.drop_store_version,
            self.header.metadata_version,
            self.header.manifest_version,
            self.blob.inodes.len(),
            self.blob.dir_nodes.len(),
            self.store.slab_count(),
            self.store.drop_count(),
            self.image_bytes,
            index,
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
// Press-time path-index builder (spec 20 §10)
// ---------------------------------------------------------------------

/// Options for [`attach_path_index`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PathIndexOptions {
    /// The opt-in `--align-extents` press flag (spec 20 §10.3): append
    /// page-aligned verbatim copies of every regular file at least one
    /// page long that has no in-place aligned extent, so the POSIX map
    /// tier can map them. Off by default — the copies add image bytes.
    pub align_extents: bool,
}

/// One drop's location inside the image (for extent planning).
struct DropPlacement {
    /// Absolute image offset of the drop's plaintext bytes, when the
    /// drop is stored verbatim (codec `store`, no aead/ec/dict/seekable).
    stored_at: Option<u64>,
    /// The drop's plaintext length.
    plaintext_len: u64,
}

/// Build the path-index side table (spec 20 §10) and append it to a
/// self-contained limnifs image (`manifest + appended slabs`, exactly
/// what the limnifs writers emit). Returns the image with the section
/// appended; the writer's own bytes stay unchanged.
///
/// This is the writer path's single owner: both `tfs mkimage` and
/// `tebako press` call it, so the table has one producer.
pub fn attach_path_index(mut image: Vec<u8>, options: PathIndexOptions) -> Result<Vec<u8>, i32> {
    let walk = parse_manifest_prefix(&image)?;
    let (spans, _) = slab_spans(&image, walk.slabs_start, &walk.slab_index)?;
    let slabs_end = spans
        .last()
        .map(|(_, end)| *end)
        .unwrap_or(walk.slabs_start);
    if slabs_end != image.len() {
        // Not a fresh writer output (trailing bytes / already indexed):
        // the builder never re-indexes.
        return Err(libc::EINVAL);
    }

    // Drop placements: a store-codec plaintext drop's bytes sit verbatim
    // in the slab's solid window, at a known absolute image offset.
    let mut drops: HashMap<[u8; 32], DropPlacement> = HashMap::new();
    let mut views: Vec<SlabView<'_>> = Vec::with_capacity(spans.len());
    for (start, end) in &spans {
        let view = parse_slab(&image[*start..*end]).map_err(open_error)?;
        let window_abs = *start as u64 + view.solid_window_offset() as u64;
        for record in view.drop_records() {
            let stored = record.representation.codec == 0
                && record.representation.aead == 0
                && record.representation.ec == 0
                && record.dict_id == limnifs_core::drop_record::NO_DICT
                && record.solid_window_index == 0
                && record.flags & limnifs_core::seekable::DROP_FLAG_SEEKABLE == 0;
            drops.insert(
                *record.drop_id.as_bytes(),
                DropPlacement {
                    stored_at: stored.then(|| window_abs + u64::from(record.offset_in_window)),
                    plaintext_len: u64::from(record.plaintext_len),
                },
            );
        }
        views.push(view);
    }
    let view_of_drop: HashMap<[u8; 32], usize> = {
        let mut m = HashMap::new();
        for (ordinal, view) in views.iter().enumerate() {
            for record in view.drop_records() {
                m.entry(*record.drop_id.as_bytes()).or_insert(ordinal);
            }
        }
        m
    };

    // The metadata-tree walk (the same BFS the backend's walk runs),
    // recording every entry with its children in writer order.
    let mut by_number: HashMap<u64, usize> = HashMap::with_capacity(walk.blob.inodes.len());
    for (idx, inode) in walk.blob.inodes.iter().enumerate() {
        by_number.entry(inode.number).or_insert(idx);
    }
    let mut by_dir_hash: HashMap<[u8; 32], usize> =
        HashMap::with_capacity(walk.blob.dir_nodes.len());
    for (idx, node) in walk.blob.dir_nodes.iter().enumerate() {
        by_dir_hash
            .entry(dir_node_hash(&node.entries))
            .or_insert(idx);
    }

    let mut entries: Vec<IndexEntryInput> = Vec::with_capacity(walk.blob.inodes.len());
    let mut queue: VecDeque<(String, u64)> = VecDeque::new();
    queue.push_back((String::new(), walk.root));
    while let Some((path, number)) = queue.pop_front() {
        let Some(&inode_idx) = by_number.get(&number) else {
            continue;
        };
        let inode = &walk.blob.inodes[inode_idx];
        let mut children: Vec<IndexChildInput> = Vec::new();
        let mut is_dir = false;
        if let ContentHandle::Directory(dir_hash) = &inode.content_handle {
            if let Some(&node_idx) = by_dir_hash.get(dir_hash) {
                is_dir = true;
                for entry in &walk.blob.dir_nodes[node_idx].entries {
                    let child_path = if path.is_empty() {
                        entry.name.clone()
                    } else {
                        format!("{path}/{}", entry.name)
                    };
                    children.push(IndexChildInput {
                        name: entry.name.clone(),
                        is_dir: entry.entry_type
                            == limnifs_core::directory_node::entry_type::DIRECTORY,
                    });
                    queue.push_back((child_path, entry.inode_number));
                }
            }
        }

        // Extent plan (spec 20 §10.3): an in-place aligned store drop
        // needs no copy; with `--align-extents` every other regular
        // file at least one page long gets a page-aligned verbatim copy.
        let extent = match &inode.content_handle {
            ContentHandle::SliceMap(slices) if inode.is_regular() => {
                let size: u64 = slices
                    .iter()
                    .map(|s| s.file_byte_end - s.file_byte_start)
                    .sum();
                let in_place = if let [slice] = slices.as_slice() {
                    drops
                        .get(slice.drop_id.as_bytes())
                        .and_then(|d| d.stored_at.map(|at| (d, at)))
                        .filter(|(d, at)| {
                            slice.file_byte_start == 0
                                && slice.drop_byte_start == 0
                                && u64::from(slice.drop_byte_len) == size
                                && d.plaintext_len == size
                                && *at % path_index::PATH_INDEX_ALIGN == 0
                        })
                        .map(|(_, at)| ExtentSource::InPlace {
                            offset: at,
                            len: size,
                        })
                } else {
                    None
                };
                match in_place {
                    Some(e) => Some(e),
                    None if options.align_extents && size >= ALIGNED_COPY_MIN_BYTES => {
                        let bytes = materialize_slices(slices, &views, &view_of_drop)?;
                        Some(ExtentSource::Appended(bytes))
                    }
                    None => None,
                }
            }
            ContentHandle::InlineData(data)
                if options.align_extents
                    && inode.is_regular()
                    && data.len() as u64 >= ALIGNED_COPY_MIN_BYTES =>
            {
                Some(ExtentSource::Appended(data.clone()))
            }
            _ => None,
        };

        entries.push(IndexEntryInput {
            path,
            inode_number: inode.number,
            inode_index: inode_idx as u64,
            is_dir,
            children,
            extent,
        });
    }

    let base_offset = image.len() as u64;
    let section = path_index::encode(
        &entries,
        walk.root,
        walk.blob.inodes.len() as u64,
        base_offset,
    )?;
    image.extend_from_slice(&section);
    Ok(image)
}

/// Materialize a file's bytes from its slice map through the parsed slab
/// views (the press-time copy path for `--align-extents`).
fn materialize_slices(
    slices: &[limnifs_core::inode::SliceRef],
    views: &[SlabView<'_>],
    view_of_drop: &HashMap<[u8; 32], usize>,
) -> Result<Vec<u8>, i32> {
    let mut out: Vec<u8> = Vec::with_capacity(
        slices
            .iter()
            .map(|s| (s.file_byte_end - s.file_byte_start) as usize)
            .sum(),
    );
    let mut expect = 0u64;
    for slice in slices {
        let span = slice.file_byte_end - slice.file_byte_start;
        if slice.file_byte_start != expect || u64::from(slice.drop_byte_len) != span {
            return Err(open_error(CoreError::Corrupt {
                reason: "slice map is not contiguous (cannot align extents)".to_string(),
            }));
        }
        let ordinal = *view_of_drop.get(slice.drop_id.as_bytes()).ok_or_else(|| {
            open_error(CoreError::Corrupt {
                reason: "slice references a drop no slab carries".to_string(),
            })
        })?;
        let plaintext = views[ordinal]
            .plaintext_for(slice.drop_id.as_bytes())
            .ok_or_else(|| {
                open_error(CoreError::Corrupt {
                    reason: "slice references a drop no slab carries".to_string(),
                })
            })?
            .map_err(serve_error)?;
        let lo = slice.drop_byte_start as usize;
        let hi = lo + span as usize;
        if hi > plaintext.len() {
            return Err(open_error(CoreError::Corrupt {
                reason: "slice window exceeds the drop plaintext".to_string(),
            }));
        }
        out.extend_from_slice(&plaintext[lo..hi]);
        expect = slice.file_byte_end;
    }
    Ok(out)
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

    // ---------------------------------------------------------------
    // The path-index side table (spec 20 §10)
    // ---------------------------------------------------------------

    /// The fixture tree's image plus its indexed twin
    /// ([`attach_path_index`], optionally with `--align-extents`).
    fn indexed_fixture(align_extents: bool) -> (tempfile::TempDir, Vec<u8>, Vec<u8>) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("hello.txt"), b"hello, limnifs\n").unwrap();
        std::fs::write(root.join("sub").join("nested.txt"), b"nested content here").unwrap();
        std::fs::write(root.join("big.bin"), big_payload()).unwrap();
        let base = build_image(root);
        let indexed = attach_path_index(base.clone(), PathIndexOptions { align_extents })
            .expect("the path index attaches");
        (tmp, base, indexed)
    }

    fn read_window(backend: &LimnifsBackend, path: &str, offset: u64, len: usize) -> Vec<u8> {
        let mut buf = vec![0u8; len];
        let mut filled = 0usize;
        while filled < len {
            let n = backend
                .pread(path, &mut buf[filled..], offset + filled as u64)
                .expect("read");
            if n == 0 {
                break;
            }
            filled += n;
        }
        buf.truncate(filled);
        buf
    }

    #[test]
    fn path_index_answers_identically_to_the_walk() {
        let (_tmp, base, indexed) = indexed_fixture(false);
        let walk = LimnifsBackend::from_image(base).expect("walk mounts");
        let accepted = LimnifsBackend::from_image(indexed).expect("indexed mounts");
        assert!(
            walk.path_index_info().is_none(),
            "a pre-index image has no table"
        );
        let info = accepted
            .path_index_info()
            .expect("the indexed image reports the table");
        // root + sub + hello.txt + sub/nested.txt + big.bin
        assert_eq!(info.entries, 5, "{info:?}");
        // root's three children + sub's one
        assert_eq!(info.children, 4, "{info:?}");

        for path in [
            "",
            "sub",
            "hello.txt",
            "sub/nested.txt",
            "big.bin",
            "nope",
            "sub/nope",
        ] {
            assert_eq!(walk.stat(path), accepted.stat(path), "stat '{path}'");
            let w = walk.read_dir(path);
            let a = accepted.read_dir(path);
            match (&w, &a) {
                (Ok(w), Ok(a)) => {
                    let shape = |v: &[RawDirEntry]| {
                        v.iter()
                            .map(|e| (e.name.clone(), e.is_dir))
                            .collect::<Vec<_>>()
                    };
                    assert_eq!(shape(w), shape(a), "readdir order '{path}'");
                }
                (Err(w), Err(a)) => assert_eq!(w, a, "readdir errno '{path}'"),
                other => panic!("readdir diverged for '{path}': {other:?}"),
            }
        }
        // pread parity: inline, nested, slab-backed (windows crossing drops).
        for (path, off, len) in [
            ("hello.txt", 0u64, 15usize),
            ("sub/nested.txt", 7, 10),
            ("big.bin", 0, 4096),
            ("big.bin", 77_777, 30_000),
            ("big.bin", 199_950, 128),
        ] {
            assert_eq!(
                read_window(&walk, path, off, len),
                read_window(&accepted, path, off, len),
                "pread '{path}' at {off}+{len}"
            );
        }
        // A readdir of a directory answers its children in writer order.
        let children: Vec<String> = accepted
            .read_dir("")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        let walk_children: Vec<String> = walk
            .read_dir("")
            .unwrap()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert_eq!(children, walk_children);
    }

    #[test]
    fn indexed_mount_keeps_the_info_surface_and_reads_the_section() {
        let (_tmp, _base, indexed) = indexed_fixture(false);
        let accepted = LimnifsBackend::from_image(indexed).expect("mounts");
        let json = accepted.image_info_json().expect("surface");
        assert!(json.contains("\"path_index\":{\"present\":true"), "{json}");
        assert!(json.contains("\"type\":\"PATH_INDEX\""), "{json}");
    }

    #[test]
    fn a_corrupt_or_unknown_path_index_fails_closed_at_open() {
        let (_tmp, _base, mut indexed) = indexed_fixture(false);
        let magic_at = indexed
            .windows(path_index::PATH_INDEX_MAGIC.len())
            .rposition(|w| w == path_index::PATH_INDEX_MAGIC)
            .expect("the section magic is present");

        // Checksum corruption (flip a table byte after the header).
        let mut corrupted = indexed.clone();
        corrupted[magic_at + path_index::PATH_INDEX_HEADER_LEN] ^= 0xFF;
        assert_eq!(
            LimnifsBackend::from_image(corrupted).unwrap_err(),
            libc::EINVAL,
            "a broken table fails closed, never a silent walk"
        );

        // Unknown version → named ENOTSUP.
        let mut future = indexed.clone();
        future[magic_at + 8..magic_at + 12].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(
            LimnifsBackend::from_image(future).unwrap_err(),
            libc::ENOTSUP
        );

        // Truncated section → EINVAL.
        indexed.truncate(indexed.len() - 1);
        assert!(matches!(
            LimnifsBackend::from_image(indexed).unwrap_err(),
            libc::EINVAL | libc::ENOTSUP
        ));
    }

    #[test]
    fn trailing_garbage_after_the_index_is_still_einval() {
        let (_tmp, _base, mut indexed) = indexed_fixture(false);
        indexed.extend_from_slice(b"garbage");
        // Trailing bytes after a valid section contradict its declared
        // length: fail closed, never a silent partial read.
        assert_eq!(
            LimnifsBackend::from_image(indexed).unwrap_err(),
            libc::EINVAL
        );
    }

    #[test]
    fn a_pre_index_image_keeps_working_and_reports_no_map_tier() {
        let (_tmp, base, _indexed) = indexed_fixture(false);
        let walk = LimnifsBackend::from_image(base).expect("the old fixture still mounts");
        assert!(walk.path_index_info().is_none());
        assert!(walk.map_extent("big.bin").is_none());
        let mut buf = [0u8; 16];
        let n = walk.pread("hello.txt", &mut buf, 0).unwrap();
        assert_eq!(&buf[..n], b"hello, limnifs\n");
    }

    #[test]
    fn attached_index_without_align_extents_records_no_extents() {
        let (_tmp, _base, indexed) = indexed_fixture(false);
        let accepted = LimnifsBackend::from_image(indexed).expect("mounts");
        assert_eq!(accepted.path_index_info().unwrap().extents, 0);
        assert!(accepted.map_extent("big.bin").is_none());
    }

    #[test]
    fn align_extents_enables_the_map_tier_with_byte_identical_content() {
        let (_tmp, _base, indexed) = indexed_fixture(true);
        let image_len = indexed.len();
        let accepted = LimnifsBackend::from_image(indexed.clone()).expect("mounts");
        let info = accepted.path_index_info().unwrap();
        // Only big.bin is at least one page long in this fixture.
        assert_eq!(info.extents, 1, "{info:?}");
        let extent = accepted
            .map_extent("big.bin")
            .expect("big.bin carries a page-aligned extent");
        assert_eq!(extent.offset % path_index::PATH_INDEX_ALIGN, 0);
        assert_eq!(extent.len, 200_000);
        assert!(extent.offset as usize + extent.len as usize <= image_len);
        // Small and directory entries stay on the materialize tier.
        assert!(accepted.map_extent("hello.txt").is_none());
        assert!(accepted.map_extent("sub").is_none());
        assert!(accepted.map_extent("nope").is_none());

        // The result is deterministic: attaching twice yields the same
        // bytes (the index's own reproducibility contract).
        let (_tmp2, base2, indexed2) = indexed_fixture(true);
        assert_eq!(
            indexed.len(),
            indexed2.len(),
            "same tree → same image length (fixture mtimes may differ, so only the length is pinned)"
        );
        let _ = base2;

        // The map tier serves the same bytes as the read path (POSIX).
        #[cfg(unix)]
        {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("indexed.tfs");
            std::fs::write(&path, &indexed).unwrap();
            let mapped =
                crate::map_tier::map_region(&path.to_string_lossy(), extent.offset, extent.len)
                    .expect("the extent maps");
            let expected = read_window(&accepted, "big.bin", 0, 200_000);
            assert_eq!(mapped.bytes(), expected.as_slice());
        }
    }

    #[test]
    fn the_map_tier_follows_the_cow_overlay() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path();
        std::fs::write(root.join("kept.bin"), big_payload()).unwrap();
        let second: Vec<u8> = (0..200_000u32)
            .map(|i| ((i.wrapping_mul(40503) >> 9) & 0xFF) as u8)
            .collect();
        std::fs::write(root.join("modified.bin"), &second).unwrap();
        let base = build_image(root);
        let indexed = attach_path_index(
            base,
            PathIndexOptions {
                align_extents: true,
            },
        )
        .expect("attach");
        let image_path = tmp.path().join("cow.tfs");
        std::fs::write(&image_path, &indexed).unwrap();
        let overlay = tempfile::tempdir().unwrap();
        let mount = crate::mount::build_from_file_with_mode(
            &image_path.to_string_lossy(),
            "/mnt",
            crate::mount::MountMode::Cow,
            Some(&crate::mount::Overlay::new(
                overlay.path().to_string_lossy(),
            )),
        )
        .expect("COW mount");
        // Untouched files keep their base extent through the overlay.
        assert!(mount.backend.map_extent("kept.bin").is_some());
        assert!(mount.backend.map_extent("modified.bin").is_some());
        // Modify one file: the overlay shadows it, the map tier falls
        // back (named), and the read path serves the COW bytes.
        let writable = mount.backend.writable().expect("COW exposes writes");
        writable.pwrite("modified.bin", b"overlay!", 0).unwrap();
        assert!(
            mount.backend.map_extent("modified.bin").is_none(),
            "the COW overlay shadows the base extent"
        );
        assert!(mount.backend.map_extent("kept.bin").is_some());
        let mut buf = [0u8; 8];
        let n = mount.backend.pread("modified.bin", &mut buf, 0).unwrap();
        assert_eq!(&buf[..n], b"overlay!");
    }

    #[test]
    fn c_abi_map_extent_reports_the_aligned_range_for_an_open_fd() {
        let _guard = crate::context::lock_global_context();
        let (_tmp, _base, indexed) = indexed_fixture(true);
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mapped.tfs");
        std::fs::write(&path, &indexed).unwrap();
        let cpath = std::ffi::CString::new(path.to_string_lossy().into_owned()).unwrap();
        let cmount = std::ffi::CString::new("/map").unwrap();
        let big = std::ffi::CString::new("/map/big.bin").unwrap();
        let small = std::ffi::CString::new("/map/hello.txt").unwrap();
        unsafe {
            crate::c_api::tebako_fs_unmount();
            assert_eq!(
                crate::c_api::tebako_fs_init_from_file(cpath.as_ptr(), cmount.as_ptr()),
                0
            );
            let mut archive = [0u8; 1024];
            let mut off = 0u64;
            let mut len = 0u64;
            let fd = crate::c_api::tebako_fs_open(big.as_ptr(), libc::O_RDONLY);
            assert!(fd >= 0);
            let rc = crate::c_api::tebako_fs_map_extent(
                fd,
                0,
                200_000,
                archive.as_mut_ptr().cast(),
                archive.len(),
                &mut off,
                &mut len,
            );
            assert_eq!(rc, 0, "errno {}", crate::c_api::tebako_get_errno());
            let reported = std::ffi::CStr::from_ptr(archive.as_ptr().cast())
                .to_str()
                .unwrap();
            assert_eq!(reported, path.to_string_lossy().as_ref());
            assert_eq!(off % path_index::PATH_INDEX_ALIGN, 0);
            assert_eq!(len, 200_000);
            // The reported range is the backend's own extent.
            let mount = crate::mount::build_from_file(&path.to_string_lossy(), "/x").unwrap();
            let extent = mount.backend.map_extent("big.bin").expect("aligned extent");
            assert_eq!((extent.offset, extent.len), (off, len));

            // A range crossing the extent is the named fallback.
            let rc = crate::c_api::tebako_fs_map_extent(
                fd,
                0,
                200_001,
                archive.as_mut_ptr().cast(),
                archive.len(),
                &mut off,
                &mut len,
            );
            assert_eq!(rc, -1);
            assert_eq!(crate::c_api::tebako_get_errno(), libc::ENOTSUP);
            crate::c_api::tebako_fs_close(fd);

            // A file without an aligned extent is the named fallback too.
            let fd = crate::c_api::tebako_fs_open(small.as_ptr(), libc::O_RDONLY);
            assert!(fd >= 0);
            let rc = crate::c_api::tebako_fs_map_extent(
                fd,
                0,
                15,
                archive.as_mut_ptr().cast(),
                archive.len(),
                &mut off,
                &mut len,
            );
            assert_eq!(rc, -1);
            assert_eq!(crate::c_api::tebako_get_errno(), libc::ENOTSUP);

            // A buffer too small for the archive path is ERANGE.
            let big_fd = crate::c_api::tebako_fs_open(big.as_ptr(), libc::O_RDONLY);
            let rc = crate::c_api::tebako_fs_map_extent(
                big_fd,
                0,
                200_000,
                archive.as_mut_ptr().cast(),
                2,
                &mut off,
                &mut len,
            );
            assert_eq!(rc, -1);
            assert_eq!(crate::c_api::tebako_get_errno(), libc::ERANGE);
            crate::c_api::tebako_fs_close(big_fd);
            crate::c_api::tebako_fs_close(fd);
            crate::c_api::tebako_fs_unmount();
        }
    }
}
