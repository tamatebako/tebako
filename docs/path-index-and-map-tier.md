# The LimniFS path index and the POSIX map tier

Companion note to spec 20 §10 (normative). What the side table is, where
the ownership boundary sits, and what the map tier can and cannot serve.

## Why

`limnifs-core` / `limnifs-write` (external crates) carry the metadata
blob as a flat inode array plus directory nodes; a path lookup is a tree
walk over them. The backend builds the walk's maps once at mount-open
(tebako#1057: the blob's own lookups are linear scans), so every process
that mounts a closure-wide image pays an O(N) walk with per-entry string
allocation, and `readdir` resolves each directory node by hash. The
index moves that cost to press time: one hash probe and a direct inode
array read per lookup, `readdir` from the same child table, no open-time
map construction.

## Ownership boundary

`TPIDX01` is a **tebako product section** appended after the limnifs
slab region — never a limnifs format section. The upstream writer cannot
emit it and is unchanged; the product's image assembly step appends it
(`tfs::backends_limnifs::attach_path_index`, called by `tfs mkimage` and
by `tebako press` for a target runtime line at or above the floor below).
A non-tebako limnifs reader sees trailing bytes after the last slab and
refuses the image by its own rule. The wire format lives in
`crates/tfs/src/path_index.rs` (the one owner); spec 20 §10.2 describes
it.

## The runtime floor

Because that refusal is a mount-open failure (EINVAL on the payload
mount), a press attaches the section only when the runtime line it
presses for can read it: `PATH_INDEX_RUNTIME_FLOOR` (owned by
`tebako-resolve`, the first runtime line whose reader accepts the
table). Below the floor the image is the writer's own bytes — no side
table, lookups by the metadata walk — and every published runtime
opens it. `--align-extents` needs the table (the extent records live in
it), so asking for it below the floor is a named refusal that names the
floor. `tfs mkimage` mounts its images with the same tool version that
wrote them and always attaches the table.

## Layout, in one paragraph

A 160-byte header (magic, version 1, flags, counts, offsets, root
inode, the metadata blob's inode count, the section length, a BLAKE3
checksum over the tables), then the open-addressed bucket array
(FNV-1a 64 of the path, linear probing), the entry records (path offset
and length, stored hash, inode number, inode index, child range, extent
index), the names blob, the child records (name + is-dir, in the
writer's directory order — the `readdir` order), and the extent records
(`image_offset`, `len`, 64 KiB-aligned). An optional page-aligned blob
follows the tables when `--align-extents` appended copies. Everything is
little-endian and deterministic.

## `--align-extents`

Off by default: the copies add image bytes (up to ~2× for an
incompressible payload). When on, every regular file at least 4 KiB long
with no in-place aligned store drop gets a verbatim copy at a 64 KiB
boundary. 64 KiB is pinned in the format — it is the superset of every
POSIX page size in the field (4 KiB x86, 16 KiB Apple Silicon, 64 KiB
Linux arm64), and `mmap(2)` demands alignment to the running kernel's
page size, so an image's bytes never depend on the press host.

The external writer cannot place drops at chosen offsets; alignment
therefore lives in the product's assembly step, not in a format change.

## The map tier

`Backend::map_extent(path)` answers the extent when the file's whole
content sits in one page-aligned, verbatim range — else `None`, the
named fallback to the materialize (read-and-fill) tier. The preload
shim's `mmap` interpose (linux `mmap`/`mmap64`, macOS `mmap`) asks the
engine (`tebako_fs_map_extent`) and maps the archive file directly when
an extent covers the requested range; otherwise it keeps the anonymous
pre-filled mapping. Both tiers answer the same bytes.

### Limits (named)

- COW overlay: a path the overlay holds (or a whiteout) declines — the
  COW bytes are served by the materialize tier. Untouched base files
  keep their extent.
- ENC transform: always declines (the ciphertext is not the content).
- Union composite: always declines — members come from different
  archive files and the mount carries only the incumbent's identity.
- Inline or compressed content: no extent exists; fallback.
- A mapping range that crosses the file's extent, an unaligned offset,
  or a mount from memory: fallback (`ENOTSUP` on the C ABI).
- Windows: the materialize tier (spec 43 §2).
- Lazy (sourced) mounts (spec 39): the index section is tolerated and
  skipped; the walk answers.

## Surfaces

- `tebako inspect --index` (human line; per slot for packages).
- `tebako inspect --json` always carries `path_index`
  (`present`, `entries`, `children`, `extents`, `bytes`).
- `tfs info --backend-json` carries the `path_index` block and the
  `PATH_INDEX` section span.
- `tebako press --align-extents` / `tfs mkimage --align-extents`.
