//! The path-index side table (spec 20 §10): a tebako-owned section a
//! limnifs image appends after its last slab.
//!
//! ## Why a side table
//!
//! `limnifs-core` / `limnifs-write` (external crates) carry the metadata
//! blob as a flat inode list plus directory nodes; a path lookup is a
//! BFS walk over that tree, and the backend re-built the whole
//! `path -> inode` map on every mount-open (tebako#1057). The index bakes
//! the answer once, at press time, so mount-open reads a prebuilt
//! open-addressed table directly from the image bytes: one FNV-1a probe
//! per lookup, no per-entry allocation, and `readdir` reads its child
//! list from the same table. Images without the section (every image
//! pressed before this change, and every foreign limnifs image) keep the
//! walk, unchanged.
//!
//! Ownership boundary (spec 20 §10.1): the index is a **tebako product**
//! table, never a limnifs format section. The upstream writer cannot
//! emit it, so the product's image assembly step (`tfs mkimage`,
//! `tebako press`) appends it after the writer's own bytes; the upstream
//! format stays byte-for-byte untouched. A reader that does not know the
//! section sees trailing bytes and rejects the image (the limnifs
//! reader's own rule) — tebako's is the only reader that accepts them.
//!
//! ## Wire format (version 1, little-endian)
//!
//! ```text
//! offset  size  field
//! 0       8     magic = "TPIDX01\0"
//! 8       4     version = 1
//! 12      4     flags (bit 0 = the image carries page-aligned extents)
//! 16      8     entry_count
//! 24      8     bucket_count (power of two, >= 1)
//! 32      8     buckets_off   (bucket_count × u32 entry index; 0xFFFFFFFF = empty)
//! 40      8     entries_off   (entry_count × 48 bytes)
//! 48      8     names_off     (names blob)
//! 56      8     names_len
//! 64      8     children_off  (child_count × 12 bytes)
//! 72      8     child_count
//! 80      8     extents_off   (extent_count × 16 bytes)
//! 88      8     extent_count
//! 96      8     root_inode
//! 104     8     inode_count   (the metadata blob's inode count)
//! 112     8     section_len   (total section bytes: tables + padding + blob)
//! 120     8     reserved (zero)
//! 128     32    checksum = BLAKE3 over the tables region with these 32
//!               bytes zeroed
//! 160     ...   buckets, entries, names, children, extents
//! ...           zero padding to a 64 KiB boundary, then the optional
//!               aligned extent blob (each payload 64 KiB-aligned)
//! ```
//!
//! Entry record (48 bytes): `name_off u32`, `name_len u32`,
//! `path_hash u64` (FNV-1a 64 over the path bytes), `inode_number u64`,
//! `inode_index u64` (position in the metadata blob's inode array),
//! `child_off u32` (`0xFFFFFFFF` for a non-directory), `child_count u32`,
//! `extent_index u32` (`0xFFFFFFFF` when the file has no aligned
//! extent), `reserved u32`.
//!
//! Child record (12 bytes): `name_off u32`, `name_len u32`,
//! `is_dir u8`, 3 reserved bytes. Children keep the writer's directory
//! order — the same order `readdir` answers.
//!
//! Extent record (16 bytes): `image_offset u64` (absolute,
//! [`PATH_INDEX_ALIGN`]-aligned), `len u64`. The bytes at
//! `image[image_offset..image_offset + len]` are byte-identical with the
//! file's content — the POSIX map tier's direct-map answer; a file
//! without an aligned extent gets no record and the map tier falls back
//! (named) to the materialize tier.
//!
//! The checksum covers the tables only (the header + the five arrays):
//! the extent blob is a verbatim copy of image content already covered
//! by the image's own trust anchors, and hashing it on every mount-open
//! would defeat the index's purpose.

use limnifs_core::hash_section;

/// Section magic. Detection keys on full equality, so trailing bytes
/// that merely start with `T` never parse.
pub const PATH_INDEX_MAGIC: &[u8; 8] = b"TPIDX01\0";

/// The only version this implementation reads or writes. An image with
/// another version fails closed (`ENOTSUP`), never a silent walk.
pub const PATH_INDEX_VERSION: u32 = 1;

/// Fixed header width (header + checksum).
pub const PATH_INDEX_HEADER_LEN: usize = 160;

/// The boundary an aligned extent's image offset sits on: 64 KiB, the
/// superset of every POSIX page size in the field (4 KiB x86, 16 KiB
/// Apple Silicon, 64 KiB Linux arm64). mmap(2) demands alignment to the
/// RUNNING kernel's page size, and the image bytes must not depend on
/// the press host's page size (a cross-platform reproducible press), so
/// the format pins one constant that divides no common page size — and a
/// 64 KiB boundary is a 4 KiB boundary too.
pub const PATH_INDEX_ALIGN: u64 = 64 * 1024;

/// Header flag bit 0: at least one page-aligned extent is present.
pub const PATH_INDEX_FLAG_ALIGNED_EXTENTS: u32 = 0x0000_0001;

/// Entry record width.
pub const PATH_INDEX_ENTRY_LEN: usize = 48;
/// Child record width.
pub const PATH_INDEX_CHILD_LEN: usize = 12;
/// Extent record width.
pub const PATH_INDEX_EXTENT_LEN: usize = 16;

/// The `none` sentinel for index-ish u32 fields.
const NONE: u32 = u32::MAX;

/// The checksum field's range inside the header.
const CHECKSUM_RANGE: std::ops::Range<usize> = 128..160;

/// FNV-1a 64-bit over the path bytes (the index's probe hash; spec 20
/// §10 pins the constants so a foreign implementation can rebuild the
/// table byte-identically).
pub fn path_hash(key: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in key.as_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn align_up(value: u64, align: u64) -> u64 {
    value.div_ceil(align) * align
}

fn read_u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn read_u64(bytes: &[u8], at: usize) -> u64 {
    let mut b = [0u8; 8];
    b.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(b)
}

// ---------------------------------------------------------------------
// Writer side (press time)
// ---------------------------------------------------------------------

/// One directory child as the writer sees it: the entry name and its
/// directory-ness (the only facts `readdir` answers).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexChildInput {
    pub name: String,
    pub is_dir: bool,
}

/// Where an entry's page-aligned extent lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtentSource {
    /// The bytes already sit page-aligned inside the image at `offset`
    /// (a store-codec drop at a PATH_INDEX_ALIGN boundary) — no copy is appended.
    InPlace { offset: u64, len: u64 },
    /// The encoder appends these bytes into the page-aligned extent blob
    /// after the tables and points the record at their image offset.
    Appended(Vec<u8>),
}

/// One entry the writer bakes into the index.
#[derive(Debug, Clone)]
pub struct IndexEntryInput {
    /// Backend-convention key: relative, `/`-separated, `""` for the root.
    pub path: String,
    pub inode_number: u64,
    /// Position in the metadata blob's inode array.
    pub inode_index: u64,
    /// True for directories (a directory with no children still carries
    /// a child range; a file never does).
    pub is_dir: bool,
    pub children: Vec<IndexChildInput>,
    pub extent: Option<ExtentSource>,
}

/// Encode the path-index section for `entries`, placed at absolute image
/// offset `base_offset` (the end of the limnifs slab region).
///
/// Fails `EINVAL` on a malformed input: unaligned in-place extent, an
/// empty appended payload, a duplicate path, or a directory carrying no
/// child list entry where a file carries one. Deterministic: the same
/// inputs produce byte-identical section bytes.
pub fn encode(
    entries: &[IndexEntryInput],
    root_inode: u64,
    inode_count: u64,
    base_offset: u64,
) -> Result<Vec<u8>, i32> {
    let entry_count = entries.len();
    if entry_count > u32::MAX as usize {
        return Err(libc::EINVAL);
    }
    // Duplicate keys would make the probe's answer depend on insertion
    // order — refuse at press time.
    {
        let mut seen = std::collections::HashSet::with_capacity(entry_count);
        for e in entries {
            if !seen.insert(e.path.as_str()) {
                return Err(libc::EINVAL);
            }
        }
    }
    let bucket_count: usize = (entry_count.saturating_mul(2)).max(1).next_power_of_two();
    if bucket_count > u32::MAX as usize {
        return Err(libc::EINVAL);
    }

    // Names blob and child table, in entry order.
    let mut names: Vec<u8> = Vec::new();
    let mut children: Vec<(u32, u32, u8)> = Vec::new();
    let mut entry_name: Vec<(u32, u32)> = Vec::with_capacity(entry_count);
    let mut entry_child: Vec<(u32, u32)> = Vec::with_capacity(entry_count);
    for e in entries {
        let off = names.len() as u32;
        names.extend_from_slice(e.path.as_bytes());
        entry_name.push((off, e.path.len() as u32));
        if e.is_dir {
            let off = children.len() as u32;
            for c in &e.children {
                let noff = names.len() as u32;
                names.extend_from_slice(c.name.as_bytes());
                children.push((noff, c.name.len() as u32, u8::from(c.is_dir)));
            }
            entry_child.push((off, e.children.len() as u32));
        } else {
            if !e.children.is_empty() {
                return Err(libc::EINVAL);
            }
            entry_child.push((NONE, 0));
        }
    }

    // Extent plan: in-place extents are already fixed; appended payloads
    // land in the page-aligned blob after the tables. The tables' size
    // depends only on the record counts, so the blob's start offset is
    // known before any extent is serialized.
    let extent_count = entries.iter().filter(|e| e.extent.is_some()).count();
    let tables_len = PATH_INDEX_HEADER_LEN
        + bucket_count * 4
        + entry_count * PATH_INDEX_ENTRY_LEN
        + names.len()
        + children.len() * PATH_INDEX_CHILD_LEN
        + extent_count * PATH_INDEX_EXTENT_LEN;
    let has_appended = entries
        .iter()
        .any(|e| matches!(e.extent, Some(ExtentSource::Appended(_))));
    let blob_rel = if has_appended {
        align_up(base_offset + tables_len as u64, PATH_INDEX_ALIGN)
            .checked_sub(base_offset)
            .ok_or(libc::EINVAL)? as usize
    } else {
        tables_len
    };
    let mut blob: Vec<u8> = Vec::new();
    let mut extents: Vec<(u64, u64)> = Vec::with_capacity(extent_count);
    let mut entry_extent: Vec<u32> = Vec::with_capacity(entry_count);
    for e in entries {
        match &e.extent {
            None => entry_extent.push(NONE),
            Some(ExtentSource::InPlace { offset, len }) => {
                if *len == 0 || offset % PATH_INDEX_ALIGN != 0 {
                    return Err(libc::EINVAL);
                }
                entry_extent.push(extents.len() as u32);
                extents.push((*offset, *len));
            }
            Some(ExtentSource::Appended(bytes)) => {
                if bytes.is_empty() {
                    return Err(libc::EINVAL);
                }
                let offset = base_offset + blob_rel as u64 + blob.len() as u64;
                if !offset.is_multiple_of(PATH_INDEX_ALIGN) {
                    return Err(libc::EINVAL);
                }
                entry_extent.push(extents.len() as u32);
                extents.push((offset, bytes.len() as u64));
                blob.extend_from_slice(bytes);
                let padded = align_up(blob.len() as u64, PATH_INDEX_ALIGN) as usize;
                blob.resize(padded, 0);
            }
        }
    }

    let buckets_off = PATH_INDEX_HEADER_LEN;
    let entries_off = buckets_off + bucket_count * 4;
    let names_off = entries_off + entry_count * PATH_INDEX_ENTRY_LEN;
    let children_off = names_off + names.len();
    let extents_off = children_off + children.len() * PATH_INDEX_CHILD_LEN;

    let mut section = vec![0u8; blob_rel + blob.len()];
    section[..8].copy_from_slice(PATH_INDEX_MAGIC);
    section[8..12].copy_from_slice(&PATH_INDEX_VERSION.to_le_bytes());
    let flags = if extent_count > 0 {
        PATH_INDEX_FLAG_ALIGNED_EXTENTS
    } else {
        0
    };
    section[12..16].copy_from_slice(&flags.to_le_bytes());
    section[16..24].copy_from_slice(&(entry_count as u64).to_le_bytes());
    section[24..32].copy_from_slice(&(bucket_count as u64).to_le_bytes());
    section[32..40].copy_from_slice(&(buckets_off as u64).to_le_bytes());
    section[40..48].copy_from_slice(&(entries_off as u64).to_le_bytes());
    section[48..56].copy_from_slice(&(names_off as u64).to_le_bytes());
    section[56..64].copy_from_slice(&(names.len() as u64).to_le_bytes());
    section[64..72].copy_from_slice(&(children_off as u64).to_le_bytes());
    section[72..80].copy_from_slice(&(children.len() as u64).to_le_bytes());
    section[80..88].copy_from_slice(&(extents_off as u64).to_le_bytes());
    section[88..96].copy_from_slice(&(extent_count as u64).to_le_bytes());
    section[96..104].copy_from_slice(&root_inode.to_le_bytes());
    section[104..112].copy_from_slice(&inode_count.to_le_bytes());
    let total_len = section.len() as u64;
    section[112..120].copy_from_slice(&total_len.to_le_bytes());
    // 120..128 reserved (zero); 128..160 checksum (filled below).

    // Buckets: open addressing, linear probe, the probe hash the reader
    // uses. Every entry lands exactly once.
    let mask = bucket_count - 1;
    let mut buckets = vec![NONE; bucket_count];
    for (idx, e) in entries.iter().enumerate() {
        let mut slot = (path_hash(&e.path) as usize) & mask;
        while buckets[slot] != NONE {
            slot = (slot + 1) & mask;
        }
        buckets[slot] = idx as u32;
    }
    for (i, b) in buckets.iter().enumerate() {
        section[buckets_off + i * 4..buckets_off + i * 4 + 4].copy_from_slice(&b.to_le_bytes());
    }
    for (i, e) in entries.iter().enumerate() {
        let at = entries_off + i * PATH_INDEX_ENTRY_LEN;
        let (noff, nlen) = entry_name[i];
        let (coff, clen) = entry_child[i];
        section[at..at + 4].copy_from_slice(&noff.to_le_bytes());
        section[at + 4..at + 8].copy_from_slice(&nlen.to_le_bytes());
        section[at + 8..at + 16].copy_from_slice(&path_hash(&e.path).to_le_bytes());
        section[at + 16..at + 24].copy_from_slice(&e.inode_number.to_le_bytes());
        section[at + 24..at + 32].copy_from_slice(&e.inode_index.to_le_bytes());
        section[at + 32..at + 36].copy_from_slice(&coff.to_le_bytes());
        section[at + 36..at + 40].copy_from_slice(&clen.to_le_bytes());
        section[at + 40..at + 44].copy_from_slice(&entry_extent[i].to_le_bytes());
        // at + 44..at + 48 reserved (zero)
    }
    section[names_off..names_off + names.len()].copy_from_slice(&names);
    for (i, (noff, nlen, is_dir)) in children.iter().enumerate() {
        let at = children_off + i * PATH_INDEX_CHILD_LEN;
        section[at..at + 4].copy_from_slice(&noff.to_le_bytes());
        section[at + 4..at + 8].copy_from_slice(&nlen.to_le_bytes());
        section[at + 8] = *is_dir;
    }
    for (i, (offset, len)) in extents.iter().enumerate() {
        let at = extents_off + i * PATH_INDEX_EXTENT_LEN;
        section[at..at + 8].copy_from_slice(&offset.to_le_bytes());
        section[at + 8..at + 16].copy_from_slice(&len.to_le_bytes());
    }
    // Checksum last: the tables with the checksum field itself zeroed.
    let checksum = hash_section(&section[..tables_len]);
    section[CHECKSUM_RANGE].copy_from_slice(&checksum);
    section[blob_rel..].copy_from_slice(&blob);
    Ok(section)
}

// ---------------------------------------------------------------------
// Reader side (mount-open)
// ---------------------------------------------------------------------

/// One parsed child of a directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathIndexChild<'a> {
    pub name: &'a str,
    pub is_dir: bool,
}

/// A mounted path-index table over the image's own bytes.
#[derive(Debug, Clone)]
pub struct PathIndex {
    /// The tables region (header + arrays) — never the extent blob.
    tables: Vec<u8>,
    entry_count: u64,
    bucket_count: u64,
    buckets_off: usize,
    entries_off: usize,
    name_off: usize,
    name_len: usize,
    child_off: usize,
    child_count: u64,
    extent_off: usize,
    extent_count: u64,
    flags: u32,
    root_inode: u64,
    inode_count: u64,
}

/// One entry resolved by [`PathIndex::lookup`].
#[derive(Debug, Clone, Copy)]
pub struct PathIndexEntry<'a> {
    index: &'a PathIndex,
    at: usize,
}

impl<'a> PathIndexEntry<'a> {
    fn u32_at(&self, field: usize) -> u32 {
        read_u32(&self.index.tables, self.at + field)
    }

    /// The key bytes (the path, UTF-8 from the writer).
    pub fn path(&self) -> &'a str {
        let off = self.index.name_off + self.u32_at(0) as usize;
        let len = self.u32_at(4) as usize;
        std::str::from_utf8(&self.index.tables[off..off + len]).unwrap_or("")
    }

    /// The stored probe hash.
    pub fn path_hash(&self) -> u64 {
        read_u64(&self.index.tables, self.at + 8)
    }

    /// The inode number the metadata blob carries for this path.
    pub fn inode_number(&self) -> u64 {
        read_u64(&self.index.tables, self.at + 16)
    }

    /// The position in the metadata blob's inode array.
    pub fn inode_index(&self) -> u64 {
        read_u64(&self.index.tables, self.at + 24)
    }

    /// True when the entry is a directory (it carries a child range).
    pub fn is_dir(&self) -> bool {
        self.u32_at(32) != NONE
    }

    /// The entry's direct children, in writer (`readdir`) order.
    pub fn children(&self) -> Vec<PathIndexChild<'a>> {
        let off = self.u32_at(32);
        let count = self.u32_at(36);
        if off == NONE {
            return Vec::new();
        }
        (0..count).filter_map(|i| self.child(off + i)).collect()
    }

    fn child(&self, ordinal: u32) -> Option<PathIndexChild<'a>> {
        let ord = ordinal as usize;
        if ord >= self.index.child_count as usize {
            return None;
        }
        let at = self.index.child_off + ord * PATH_INDEX_CHILD_LEN;
        let noff = self.index.name_off + read_u32(&self.index.tables, at) as usize;
        let nlen = read_u32(&self.index.tables, at + 4) as usize;
        let name = std::str::from_utf8(&self.index.tables[noff..noff + nlen]).ok()?;
        Some(PathIndexChild {
            name,
            is_dir: self.index.tables[at + 8] != 0,
        })
    }

    /// The page-aligned extent carrying this file's bytes, when present:
    /// `(absolute image offset, len)`.
    pub fn extent(&self) -> Option<(u64, u64)> {
        let idx = self.u32_at(40);
        if idx == NONE {
            return None;
        }
        let at = self.index.extent_off + idx as usize * PATH_INDEX_EXTENT_LEN;
        Some((
            read_u64(&self.index.tables, at),
            read_u64(&self.index.tables, at + 8),
        ))
    }
}

impl PathIndex {
    /// Parse the section at the end of a limnifs image (`section` starts
    /// at absolute image offset `base_offset`).
    ///
    /// Fail-closed (spec 20 §10): a structural violation or checksum
    /// mismatch is `EINVAL`; an unknown version is `ENOTSUP` — never a
    /// silent walk behind a broken table.
    pub fn parse(section: &[u8], base_offset: u64) -> Result<PathIndex, i32> {
        if section.len() < PATH_INDEX_HEADER_LEN || &section[..8] != PATH_INDEX_MAGIC {
            return Err(libc::EINVAL);
        }
        let version = read_u32(section, 8);
        if version != PATH_INDEX_VERSION {
            tebako_log::log!(
                tebako_log::Level::Warn,
                "tfs",
                "limnifs: path index version {version} is unsupported (ENOTSUP)"
            );
            return Err(libc::ENOTSUP);
        }
        let flags = read_u32(section, 12);
        let entry_count = read_u64(section, 16);
        let bucket_count = read_u64(section, 24);
        let buckets_off = read_u64(section, 32);
        let entries_off = read_u64(section, 40);
        let names_off = read_u64(section, 48);
        let names_len = read_u64(section, 56);
        let children_off = read_u64(section, 64);
        let child_count = read_u64(section, 72);
        let extents_off = read_u64(section, 80);
        let extent_count = read_u64(section, 88);
        let root_inode = read_u64(section, 96);
        let inode_count = read_u64(section, 104);
        let section_len = read_u64(section, 112);
        if section_len != section.len() as u64 {
            // Trailing bytes after the section (or a truncated section)
            // is outside the format: fail closed.
            return Err(libc::EINVAL);
        }

        // Canonical layout: every region sits exactly where the counts
        // put it. Anything else is a malformed table.
        if bucket_count == 0
            || !bucket_count.is_power_of_two()
            || entry_count > u32::MAX as u64
            || bucket_count > u32::MAX as u64
        {
            return Err(libc::EINVAL);
        }
        let expected_buckets = PATH_INDEX_HEADER_LEN as u64;
        let expected_entries = expected_buckets
            .checked_add(bucket_count.checked_mul(4).ok_or(libc::EINVAL)?)
            .ok_or(libc::EINVAL)?;
        let expected_names = expected_entries
            .checked_add(
                entry_count
                    .checked_mul(PATH_INDEX_ENTRY_LEN as u64)
                    .ok_or(libc::EINVAL)?,
            )
            .ok_or(libc::EINVAL)?;
        let expected_children = expected_names.checked_add(names_len).ok_or(libc::EINVAL)?;
        let expected_extents = expected_children
            .checked_add(
                child_count
                    .checked_mul(PATH_INDEX_CHILD_LEN as u64)
                    .ok_or(libc::EINVAL)?,
            )
            .ok_or(libc::EINVAL)?;
        let tables_end = expected_extents
            .checked_add(
                extent_count
                    .checked_mul(PATH_INDEX_EXTENT_LEN as u64)
                    .ok_or(libc::EINVAL)?,
            )
            .ok_or(libc::EINVAL)?;
        if buckets_off != expected_buckets
            || entries_off != expected_entries
            || names_off != expected_names
            || children_off != expected_children
            || extents_off != expected_extents
        {
            return Err(libc::EINVAL);
        }
        if tables_end > section.len() as u64 {
            return Err(libc::EINVAL);
        }
        let tables_end = tables_end as usize;
        let tables = section[..tables_end].to_vec();
        let mut checksummed = tables.clone();
        for b in &mut checksummed[CHECKSUM_RANGE] {
            *b = 0;
        }
        if hash_section(&checksummed) != section[CHECKSUM_RANGE] {
            tebako_log::log!(
                tebako_log::Level::Trace,
                "tfs",
                "limnifs: path index checksum mismatch (EINVAL)"
            );
            return Err(libc::EINVAL);
        }

        let index = PathIndex {
            tables,
            entry_count,
            bucket_count,
            buckets_off: buckets_off as usize,
            entries_off: entries_off as usize,
            name_off: names_off as usize,
            name_len: names_len as usize,
            child_off: children_off as usize,
            child_count,
            extent_off: extents_off as usize,
            extent_count,
            flags,
            root_inode,
            inode_count,
        };
        index.validate(base_offset)?;
        Ok(index)
    }

    /// Every record's internal references, checked once at mount-open
    /// (pure integer work — no hashing, no allocation).
    fn validate(&self, base_offset: u64) -> Result<(), i32> {
        for slot in 0..self.bucket_count as usize {
            let b = read_u32(&self.tables, self.buckets_off + slot * 4);
            if b != NONE && b as u64 >= self.entry_count() {
                return Err(libc::EINVAL);
            }
        }
        for i in 0..self.entry_count() as usize {
            let at = self.entries_off + i * PATH_INDEX_ENTRY_LEN;
            let name_off = read_u32(&self.tables, at);
            let name_len = read_u32(&self.tables, at + 4);
            if (name_off as u64)
                .checked_add(name_len as u64)
                .ok_or(libc::EINVAL)?
                > self.name_len as u64
            {
                return Err(libc::EINVAL);
            }
            let inode_index = read_u64(&self.tables, at + 24);
            if inode_index >= self.inode_count {
                return Err(libc::EINVAL);
            }
            let child_off = read_u32(&self.tables, at + 32);
            let child_count = read_u32(&self.tables, at + 36);
            if child_off != NONE
                && (child_off as u64)
                    .checked_add(child_count as u64)
                    .ok_or(libc::EINVAL)?
                    > self.child_count
            {
                return Err(libc::EINVAL);
            }
            let extent_index = read_u32(&self.tables, at + 40);
            if extent_index != NONE && extent_index as u64 >= self.extent_count {
                return Err(libc::EINVAL);
            }
        }
        for i in 0..self.child_count as usize {
            let at = self.child_off + i * PATH_INDEX_CHILD_LEN;
            let name_off = read_u32(&self.tables, at);
            let name_len = read_u32(&self.tables, at + 4);
            if (name_off as u64)
                .checked_add(name_len as u64)
                .ok_or(libc::EINVAL)?
                > self.name_len as u64
            {
                return Err(libc::EINVAL);
            }
        }
        for i in 0..self.extent_count as usize {
            let at = self.extent_off + i * PATH_INDEX_EXTENT_LEN;
            let offset = read_u64(&self.tables, at);
            let len = read_u64(&self.tables, at + 8);
            // Extents are absolute image offsets, aligned, and never
            // inside the tables themselves: an in-place extent points
            // into the image BEFORE the section (a store drop), an
            // appended extent into the blob AFTER the tables.
            if len == 0 || !offset.is_multiple_of(PATH_INDEX_ALIGN) {
                return Err(libc::EINVAL);
            }
            let tables_end_abs = base_offset
                .checked_add(self.tables.len() as u64)
                .ok_or(libc::EINVAL)?;
            if offset >= base_offset && offset < tables_end_abs {
                return Err(libc::EINVAL);
            }
        }
        Ok(())
    }

    /// Number of indexed paths.
    pub fn entry_count(&self) -> u64 {
        self.entry_count
    }

    /// Number of page-aligned extents.
    pub fn extent_count(&self) -> u64 {
        self.extent_count
    }

    /// Number of directory-child records.
    pub fn child_count(&self) -> u64 {
        self.child_count
    }

    /// The image's root inode number as the writer recorded it.
    pub fn root_inode(&self) -> u64 {
        self.root_inode
    }

    /// The metadata blob's inode count the index was built against.
    pub fn inode_count(&self) -> u64 {
        self.inode_count
    }

    /// True when the header declares page-aligned extents.
    pub fn has_aligned_extents(&self) -> bool {
        self.flags & PATH_INDEX_FLAG_ALIGNED_EXTENTS != 0
    }

    /// The side table's own byte size (tables only).
    pub fn table_bytes(&self) -> u64 {
        self.tables.len() as u64
    }

    /// One hash probe: `Some(entry)` when the key is indexed, `None`
    /// when it is absent.
    pub fn lookup(&self, key: &str) -> Option<PathIndexEntry<'_>> {
        if self.entry_count() == 0 {
            return None;
        }
        let hash = path_hash(key);
        let mask = self.bucket_count - 1;
        let mut slot = (hash & mask) as usize;
        for _ in 0..self.bucket_count {
            let b = read_u32(&self.tables, self.buckets_off + slot * 4);
            if b == NONE {
                return None;
            }
            let at = self.entries_off + b as usize * PATH_INDEX_ENTRY_LEN;
            let entry = PathIndexEntry { index: self, at };
            if entry.path_hash() == hash && entry.path().as_bytes() == key.as_bytes() {
                return Some(entry);
            }
            slot = (slot + 1) & mask as usize;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entries() -> Vec<IndexEntryInput> {
        vec![
            IndexEntryInput {
                path: String::new(),
                inode_number: 1,
                inode_index: 0,
                is_dir: true,
                children: vec![
                    IndexChildInput {
                        name: "a".to_string(),
                        is_dir: true,
                    },
                    IndexChildInput {
                        name: "f".to_string(),
                        is_dir: false,
                    },
                ],
                extent: None,
            },
            IndexEntryInput {
                path: "a".to_string(),
                inode_number: 2,
                inode_index: 1,
                is_dir: true,
                children: vec![IndexChildInput {
                    name: "g".to_string(),
                    is_dir: false,
                }],
                extent: None,
            },
            IndexEntryInput {
                path: "f".to_string(),
                inode_number: 3,
                inode_index: 2,
                is_dir: false,
                children: Vec::new(),
                extent: Some(ExtentSource::InPlace {
                    offset: 7 * PATH_INDEX_ALIGN,
                    len: 4096,
                }),
            },
            IndexEntryInput {
                path: "a/g".to_string(),
                inode_number: 4,
                inode_index: 3,
                is_dir: false,
                children: Vec::new(),
                extent: Some(ExtentSource::Appended(vec![9u8; 8192])),
            },
        ]
    }

    #[test]
    fn encode_parse_and_lookup_roundtrip() {
        let entries = sample_entries();
        let base = 8 * PATH_INDEX_ALIGN;
        let section = encode(&entries, 1, 4, base).expect("encodes");
        let index = PathIndex::parse(&section, base).expect("parses");
        assert_eq!(index.entry_count(), 4);
        assert_eq!(index.child_count(), 3);
        assert_eq!(index.extent_count(), 2);
        assert_eq!(index.root_inode(), 1);
        assert_eq!(index.inode_count(), 4);
        assert!(index.has_aligned_extents());
        assert_eq!(
            index.table_bytes() as usize,
            160 + 8 * 4
                + 4 * 48
                + {
                    let names: usize = entries
                        .iter()
                        .map(|e| {
                            e.path.len() + e.children.iter().map(|c| c.name.len()).sum::<usize>()
                        })
                        .sum();
                    names
                }
                + 3 * 12
                + 2 * 16
        );

        for e in &entries {
            let hit = index.lookup(&e.path).expect("indexed");
            assert_eq!(hit.inode_number(), e.inode_number);
            assert_eq!(hit.inode_index(), e.inode_index);
            assert_eq!(hit.is_dir(), e.is_dir);
            assert_eq!(hit.path_hash(), path_hash(&e.path));
            assert_eq!(
                hit.children()
                    .iter()
                    .map(|c| (c.name.to_string(), c.is_dir))
                    .collect::<Vec<_>>(),
                e.children
                    .iter()
                    .map(|c| (c.name.clone(), c.is_dir))
                    .collect::<Vec<_>>()
            );
        }
        assert!(index.lookup("missing").is_none());
        assert!(index.lookup("a/g/h").is_none());

        // Extents: the in-place record keeps its offset, the appended
        // payload lands PATH_INDEX_ALIGN-aligned inside the blob with
        // the same bytes.
        let f = index.lookup("f").unwrap().extent().unwrap();
        assert_eq!(f, (7 * PATH_INDEX_ALIGN, 4096));
        let g = index.lookup("a/g").unwrap().extent().unwrap();
        assert_eq!(g.1, 8192);
        assert_eq!(g.0 % PATH_INDEX_ALIGN, 0);
        assert_eq!(
            &section[g.0 as usize - base as usize..g.0 as usize - base as usize + 8192],
            &[9u8; 8192][..]
        );
        assert!(index.lookup("a").unwrap().extent().is_none());
    }

    #[test]
    fn encode_is_deterministic_and_refuses_malformed_input() {
        let entries = sample_entries();
        let base = 8 * PATH_INDEX_ALIGN;
        let a = encode(&entries, 1, 4, base).unwrap();
        let b = encode(&entries, 1, 4, base).unwrap();
        assert_eq!(a, b);

        // Unaligned in-place extent.
        let mut bad = entries.clone();
        bad[2].extent = Some(ExtentSource::InPlace {
            offset: 4096,
            len: 4096,
        });
        assert_eq!(encode(&bad, 1, 4, base).unwrap_err(), libc::EINVAL);

        // Duplicate path.
        let mut dup = entries.clone();
        dup[1].path = "f".to_string();
        assert_eq!(encode(&dup, 1, 4, base).unwrap_err(), libc::EINVAL);
    }

    #[test]
    fn parse_fails_closed_on_corruption_and_unknown_versions() {
        let entries = sample_entries();
        let base = 8 * PATH_INDEX_ALIGN;
        let section = encode(&entries, 1, 4, base).unwrap();
        let index = PathIndex::parse(&section, base).unwrap();

        // A flipped table byte breaks the checksum.
        let mut corrupt = section.clone();
        corrupt[PATH_INDEX_HEADER_LEN + 5] ^= 0x01;
        assert_eq!(PathIndex::parse(&corrupt, base).unwrap_err(), libc::EINVAL);

        // Truncation (declared length mismatch) and trailing bytes.
        assert_eq!(
            PathIndex::parse(&section[..section.len() - 1], base).unwrap_err(),
            libc::EINVAL
        );
        let mut long = section.clone();
        long.push(0);
        assert_eq!(PathIndex::parse(&long, base).unwrap_err(), libc::EINVAL);

        // Unknown version → named ENOTSUP.
        let mut future = section.clone();
        future[8..12].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(PathIndex::parse(&future, base).unwrap_err(), libc::ENOTSUP);

        // A wrong magic is never claimed.
        let mut bogus = section.clone();
        bogus[..8].copy_from_slice(b"TPIDX99\0");
        assert_eq!(PathIndex::parse(&bogus, base).unwrap_err(), libc::EINVAL);

        let _ = index;
    }
}
