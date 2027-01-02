# Spec 20 — The LimniFS backend (image format 5)

Normative specification of the LimniFS image backend: the `format_id`
allocation, the detection magic, the adapter contract against the spec 11
backend seam, the compile-separation feature family, and the writer path.
**Status: SHIPPED** — the backend (reader + writer, `format_id` 5, the
`LMFS` detection arm, the `backend-limnifs` feature) landed in tebako
v0.2.0 (#371), and LimniFS is **the default image format** for
`tfs mkimage` and `tebako press` (§6). Since tamatebako/tebako#1451 it is
also **the default FEATURE SET**: `tfs`'s default features are
LimniFS (+ `backend-remote` + the orthogonal `enc`), the C/C++ image
backends and the legacy zip/tar readers are opt-in behind
`legacy-backends` / the per-backend features (§5), and a default product
build carries no C/C++ image backend at all (§5a). Provenance: the LimniFS
team's integration proposal (2026-08-01,
`limnifs/docs/tebako-integration-proposal.md`), answered with a spec per
spec 14's design-first order.

LimniFS is a pure-Rust (`#![forbid(unsafe_code)]`), content-addressed
image format: every chunk (a **drop**) is identified by
`BLAKE3(plaintext)`, compressed per content class, and read on demand
from any byte slice. Two laws bind it exactly as they bind dwarfs-t:

- **Orthogonality law** (spec 00, spec 02 §6): `format_id` 5 answers only
  "how do I read these bytes". Runtime-role and entrypoint stay L2
  manifest semantics — nothing about limnifs changes what a payload IS.
- **Transforms law** (spec 00 invariant 5, spec 11 §4): the backend is
  read-only at runtime forever, plus a creation-time writer. COW and ENC
  stack above it unchanged; limnifs never learns to write in place.

## 1. Position

LimniFS is an **additive backend** behind the spec 11 §3 backend seam —
the sixth in-tree format (after dwarfs, squashfs, zip, the tar family),
changing nothing for existing packages, runtimes, or payloads. Its
strategic value is the compile story: the dwarfs backend pulls a C++
toolchain (vcpkg/cmake per target); `limnifs-core` compiles everywhere
Rust compiles with no system dependencies, which makes a **pure-Rust
runtime distribution** possible for the first time (§5).

The runtime-side flow is untouched. The bootstrap never mounts and never
links TFS (`crates/tebako-bootstrap/src/lib.rs`: it reads the trailer via
`tpkg`, skips runtime-role slots, and hands `--tebako-image` triples to
the runtime — spec 17 §1). The driver inside the runtime exe mounts every
slot image through the same detection chain and mount constructors as
today. A limnifs payload is one more byte shape arriving at that seam.

## 2. `format_id` allocation: 5 = limnifs

- **`TPKG_FORMAT_LIMNIFS = 5`** — the next free id after 0 auto / 1
  dwarfs / 2 squashfs / 3 zip. **4 stays the legacy role wart** (spec 02
  §6): never reused, never mounted, never given new meaning. Ids ≥ 6
  remain unallocated; the format axis never carries roles again.
- The allocation lands in `crates/tpkg` (`TPKG_FORMAT_*` constants,
  `src/lib.rs`) with the structural-validation bound raised to admit 5
  (`Slot` validation today rejects `format_id > TPKG_FORMAT_RUNTIME`).
- **Documented deviation** (spec 00 invariant 8): the reference C99
  `include/tebako/tpkg.h` (v1 bootstrap repo) keeps its bound at 4 and
  rejects a format-5 slot with its NAMED invalid error. That is
  fail-closed and correct — a v1-era reader cannot read limnifs bytes, so
  it refuses by name rather than misreading. Parity ends exactly at the
  new id; the Rust `tpkg` golden vectors are extended, not altered.
- The hint surfaces follow: `tebako-info`'s `hint_name(5)` → `limnifs`;
  the detection-derived label (spec 15) is `limnifs` via the backend's
  `name()`. The trailer's `format_id` stays a HINT — magic detection is
  authoritative (spec 02, `0 = auto`; §3 below).

## 3. Detection: the `LMFS` magic

A limnifs image opens with the 16-byte manifest header; its first four
bytes are the manifest magic:

```
offset 0: "LMFS" (0x4C 0x4D 0x46 0x53)   — MANIFEST_MAGIC, image start
```

`detect_format` (`crates/tfs/src/backend.rs`) gains the limnifs arm in
the strong-magic group, per spec 11 §3's rule (strong magic first, weak
heuristics last). Probe order, locked:

1. zip (`PK\x03\x04` / `PK\x05\x06`)
2. dwarfs (`DWARFS`)
3. squashfs (`hsqs`)
4. **limnifs (`LMFS`)** — disjoint 4-byte prefix against every arm above
5. tar envelopes (gzip `\x1f\x8b\x08`, zstd `\x28\xb5\x2f\xfd`)
6. the weak tar header-checksum heuristic — always LAST
7. `Unknown` → `EINVAL` at mount

Notes:

- The 512-byte sniff window is unchanged (the header is 16 bytes).
- `LIM1` (the SLAB magic) is a SECTION magic inside the image, never an
  offset-0 image magic — detection keys on `LMFS` only.
- A slot stamped `format_id = 5` whose bytes do not start with `LMFS`
  mounts by what the magic says (the hint never overrides detection); a
  mount of `LMFS` bytes on a build without the limnifs backend fails
  closed (§5) — never a silent re-route.

## 4. The backend contract (the adapter)

The adapter (`crates/tfs/src/backends_limnifs.rs`, pure safe Rust — the
`unsafe`-at-FFI-boundary rule never triggers, there is no FFI) maps
`limnifs-core`'s manifest/metadata/slab model onto the spec 11 `Backend`
trait. Mount-open parses, from the image byte slice (host file, file
region, memory, or VFS-file-region — spec 11 §5's four mount-source kinds
all serve one `&[u8]` core):

1. `ManifestCursor` → `parse_manifest_header` (16-byte header);
2. `parse_metadata_reference` → the metadata locator;
3. `parse_metadata_blob` → `MetadataBlob` (path → `Inode` resolution,
   explicit directory entries);
4. per-slab header validation (`parse_slab_header` — magic, seal state,
   ordinal match); the slab regions are then handed to `SlabStore`
   behind `CachedSlabStore` (limnifs#192: SIEVE drop cache, 64 MiB /
   1024 entries, plus a 32 MiB seekable-frame cache) — index only at
   open, no upfront decompression.

Trait mapping (errno-valued errors, the C ABI convention):

| trait method | limnifs answer |
|---|---|
| `name()` | `c"LimniFS"` |
| `stat(path)` | `MetadataBlob` path resolution → `Inode` (mode/type/mtime/size). `ContentHandle` size: inline length for `InlineData`/`SharedInline`, summed `SliceRef` spans for `SliceMap` |
| `has_entry_or_children(path)` | the trait DEFAULT (the stat answer) — limnifs carries explicit directory entries like dwarfs/squashfs/tar, so the write gate's held-tree check (spec 11 §11) and the jail's covered-vs-held fallthrough (spec 11 §2, spec 08) behave identically to the dwarfs backend |
| `pread(path, buf, off)` | **inline drops** (`InlineData`, `SharedInline`): served straight from the metadata blob — no slab access, no decompression. **Slab drops** (`SliceMap`): only the drops intersecting the requested window are materialized, through the decompressed-block cache (§9) when it is enabled — a hit is a slice of a resident block, a miss decodes the covering 256 KiB block through `CachedSlabStore::decoded_range_into` — else directly via `CachedSlabStore::decoded_range_into` (a seekable-container drop decodes only the covering 256 KiB frames; any other drop decodes whole once and caches, SIEVE, scan-resistant). tebako#464: a 19.5 MiB shim read in 8 KiB windows drove ~48 GiB of whole-drop re-decode pre-flip; post-flip each drop decodes at most once and the cache serves the rest. Callers clamp to EOF; short reads allowed |
| `read_dir(path)` | the inode's directory handle → `parse_directory_node` → direct children (never `.`/`..`); `ENOTDIR` on a non-directory |
| `read_link(path)` | the `Symlink` content handle's target (limnifs has symlink inodes) — spec 11 §9 router semantics apply unchanged |
| `image_info_json()` | the backend metadata surface (sections, drop counts, the `path_index` block) — feeds `tfs info --backend-json` like the dwarfs backend |
| `path_index_info()` | the baked path-index summary (§10) — `Some` for an indexed image, `None` for a pre-index/foreign one; the `tebako inspect --index` surface |
| `map_extent(path)` | the page-aligned image extent carrying the file verbatim (§10.3) — `Some` only when the image carries one; `None` is the NAMED materialize fallback |
| `writable()` | `None`, forever (transforms law) |

Error mapping — `limnifs-core`'s `CoreError` to the crate's errno channel,
named, never silent:

| `CoreError` | at mount-open | while serving |
|---|---|---|
| `TooShort`, `BadMagic` | `EINVAL` (not a limnifs image) | — |
| `Corrupt` (structural invariant, checksum) | `EINVAL` | `EIO` |
| `UnsupportedFeature` (flag id, section version, AEAD-sealed slab) | `ENOTSUP` naming the feature | `ENOTSUP` |
| path lookup miss | — | `ENOENT` |

Writes to a read-only mount fail `EROFS` at the mode gate, above the
backend — unchanged.

## 5. Compile separation: the backend feature family

Backends compile in per cargo feature; a consumer ships exactly the
formats it must read, and nothing else. This spec locks the `backend-*`
feature namespace in the `tfs` crate (the `vendored-dwarfs` /
`vendored-squashfs` names stay as aliases for one release and retire):

| feature | backend | toolchain | default |
|---|---|---|---|
| `backend-limnifs` | limnifs | **pure Rust, `#![forbid(unsafe_code)]`, no system deps** | **ON** |
| `backend-remote` | (not a format) the remote-range mount-source kind, spec 39 | pure Rust | **ON** |
| `backend-zip` | zip (`omnizip::zip`) | pure Rust | off — `legacy-backends` |
| `backend-tar` | tar (+ gz/zst envelopes — `omnizip::tar` index, checkpointed raw-DEFLATE resume, bounded-memory block zstd, all 0.21.148+) | pure Rust | off — `legacy-backends` |
| `backend-dwarfs-t` | dwarfs-t (FlatBuffers) | C++ (vcpkg/cmake via dwarfs-rs) | off — `legacy-backends` |
| `backend-squashfs` | squashfs | C (squashfs-tools-ng; POSIX-only) | off — `backend-squashfs` |

`legacy-backends` is the one umbrella opt-in: `backend-dwarfs-t` +
`backend-zip` + `backend-tar` — the whole pre-LimniFS read stack plus the
DwarFS WRITER (below). `backend-squashfs` is deliberately NOT in the
umbrella: squashfs-tools-ng is POSIX-only and its build script refuses
off POSIX, so a cross-platform consumer can carry `legacy-backends`
everywhere and add `backend-squashfs` on the POSIX legs only.

The `enc` transform feature is orthogonal and unchanged (it stacks over
any backend); it stays in the default set — the RNP/Botan crypto stack is
the recorded exception of spec 00 invariant 3 (tamatebako/tebako#1452).

### 5a. The zero-C default (tamatebako/tebako#1451)

**`tfs`'s default feature set is LimniFS-only** (`backend-limnifs`,
`backend-remote`, `enc`). No default product build depends on
`dwarfs-rs`/`dwarfs-t`, CMake or vcpkg:

| crate | default `tfs` features | legacy opt-in |
|---|---|---|
| `tfs` | `enc`, `backend-limnifs`, `backend-remote` | `legacy-backends` (+ `backend-squashfs`) |
| `tebako-cli`, `tfs-cli`, `tebako-pkg`, `tebako-info` | + `backend-zip`, `backend-tar` (pure Rust, zero toolchain cost) | the `tfs` feature (`--features tfs/legacy-backends`) |
| `tebako-driver` (inside every runtime exe) | + `backend-zip`, `backend-tar` | this crate's `legacy-backends` feature → `tfs/legacy-backends` |
| `libtfs-preload` | `backend-limnifs`, `backend-remote`, `backend-zip`, `backend-tar` (+ `enc` under `exe-shape`) | this crate's `legacy-backends` feature |
| `tebako-bootstrap` | NO backend, ever (§1) | — |
| `wasm32-wasi` runtime line (tebako#1309, spec 17 §1a) | `backend-limnifs` only | n/a — `backend-dwarfs-t`, `backend-squashfs` and `enc` are a named compile error on that target |

The **writer** follows the same law: the DwarFS writer is the dwarfs-t
`Writer`, owned by the `tfs` crate (`tfs::write_dwarfs_image`, behind
`backend-dwarfs-t`) — never by a consumer crate. In a build without the
feature `tfs mkimage --format dwarfs`, `tebako press --format dwarfs` and
the enc verbs' DwarFS write path answer the named **`ENOTSUP`**
(`ImageWriteError::Unsupported`, surfaced as `ENOTSUP: the DwarFS writer
is not compiled into this build…`), the writer-side twin of the
compiled-out rule below.

**The audit gate.** `ci/zero-c-audit.sh` walks the default dependency
graph (normal + build edges, default features) of every product crate and
fails CI when a C/C++ image backend (`dwarfs-t`, `dwarfs-t-sys`,
`sqfs-sys`, …) appears, or when any `-sys` crate outside the recorded
RNP/Botan crypto exception does. It runs in the `--no-default-features`
smoke leg (it reads `cargo tree` only — no build, no vcpkg) and the
legacy coverage rides the main test leg (`cargo test -p tfs --features
legacy-backends,backend-squashfs`), so old images stay readable where the
feature is enabled.

Per-product rules:

- **tebako-cli, tfs-cli, tebako-pkg, tebako-info** (press + tooling): the
  LimniFS set plus the pure-Rust legacy READERS; DwarFS/SquashFS reads
  and the DwarFS writer are opt-in (the package's TEST build links them —
  the golden/format-matrix fixtures are DwarFS images). A dwarfs-image
  mount or write in a default build answers the named `ENOTSUP`.
- **tebako-driver (inside every runtime exe) and libtfs-preload**: the
  LimniFS set plus the pure-Rust readers, so every default-pressed
  package runs on every default runtime. Legacy payload support is the
  explicit `legacy-backends` feature on each crate — a runtime that must
  mount a DwarFS or SquashFS image is built with it.
- **tebako-bootstrap**: NO backend, ever — it never mounts (§1); it stays
  format-agnostic and inside its size gate.

**Compiled-out rule (locked):** a mount whose detected format has no
compiled-in backend fails with the NAMED `ENOTSUP`, naming the format —
in the default (LimniFS-only) build that covers DwarFS, SquashFS, zip and
tar alike; a WRITE of an uncompiled writer fails the same named ENOTSUP
(§5a) —
the squashfs-on-Windows precedent (spec 11 §3). Never a silent re-route
to another backend, never a partial read, never a crash. The driver
surfaces it as its own named error; a lean package pressed with
`--format limnifs` run against a limnifs-less runtime fails closed with
the backend named, not with a fallback mount.

**Runtime floor for the limnifs default (the flip line, tebako v0.3.0):**
with limnifs the default writer format (§6), a default-pressed payload
runs on any runtime whose driver ships the post-flip limnifs reader —
limnifs-core ≥ 0.3.0, i.e. a runtime built on tebako ≥ v0.3.0. The flip
is **atomic and incompatible** (limnifs#192; §8's format-evolution
proof): the 0.2.65/0.3.0 line replaced the image format without a
format-version bump, so the compatibility matrix is binary —

| writer \ reader | pre-flip reader (< 0.2.65) | post-flip reader (≥ 0.3.0) |
|---|---|---|
| pre-flip image (≤ tebako v0.2.x) | mounts | **EINVAL at mount-open** |
| post-flip image (≥ tebako v0.3.0) | **EINVAL at mount-open** | mounts |

Both directions fail CLOSED (named EINVAL, verified — never a
mis-read). The store resolves the right artifact by sha256, so a
stale-format cache entry is re-fetched by digest, never patched.
A runtime without `backend-limnifs` at all keeps the older named
`ENOTSUP`; the loader never re-routes a limnifs payload to another
format.

**Writer constraints (recipe pinned post-flip; the four historical
floor constraints LIFTED):** the pre-flip recipe (below) was shaped by
four defects in readers embedding limnifs-core < 0.2.53 / omnizip ≤
0.16.78 (limnifs#186/#187/#188, omnizip-rs#315 — all fixed or mitigated
upstream long before the flip). The post-flip reader floor (limnifs-core
≥ 0.3.0) clears every one of them. The recipe stays pinned regardless —
not from reader defects but for fleet uniformity and boot-time decode
cost (lz4 is the fastest-decoding codec in the stack), each item with
its retention reason; widening any of them is a measured decision of
its own, not a side effect of a dep bump:

1. **No shared inline table** — `defaults.shared_inline = false` at
   both writer entry points. Historical: pre-0.2.53 readers rejected
   inode flag 0x08 via their reserved mask (limnifs#186, fixed in
   0.2.53; the knob shipped in 0.2.57 as limnifs#189). Retained: one
   handle kind keeps the structural test trivial and the wire cost is
   nil (the metadata blob is whole-blob compressed, so duplicate
   inline blobs compress away). **Lifted**, i.e. safe to enable
   against any post-flip reader, when a measured tree shows the dedup
   win matters.
2. **The metadata blob is lz4-HC** — `metadata_codec = "lz4-hc"`.
   Historical: a 0.16.3-era reader's brotli path failed beyond the
   small-buffer case; the omnizip-zstd decoder (≤ 0.16.78) mis-decoded
   valid frames (omnizip-rs#315). lz4-HC (codec 0x13) dispatches to the
   same fast-lz4 decoder on every reader while the hash-chain match
   finder keeps a realistic tree's blob small (the native-extension e2e
   tree: 830 KiB lz4-hc vs 1049 KiB fast lz4; the metanorma payload
   tree, ≈38 700 entries: ≈7.9 MiB). Retained on its own merits.
3. **The writer inlines metadata up to the tebako product ceiling** —
   `tfs::LIMNIFS_INLINE_METADATA_MAX_BYTES` (64 MiB on the wire,
   compressed). A self-contained tebako image cannot carry a metadata
   sidecar, so the press/mkimage recipe sets the writer's
   `defaults.metadata_externalize_threshold` to the same value (the
   limnifs default, 1000 KiB per limnifs#187, is LimniFS's floor-safe
   value for ITS readers — tebako's single-file contract needs the
   inline always); the backend's mount-open parses the reference with
   the raised ceiling. A tree whose lz4-HC blob exceeds the product
   ceiling fails press/mkimage with the named error (split the
   payload, or press dwarfs) — the documented boundary. Reader/writer
   agreement is one constant, never two hand-written copies (spec 00
   invariant 10).
4. **Content drops ride lz4-or-store** — `text_codec`/`binary_codec`
   pinned lz4, the compression tournament restricted to `store` +
   `lz4`. Historical: the two codec defects above (plus limnifs#188's
   tournament coupling, not reproducible since 0.2.54). Retained: lz4
   decode is the fastest in the stack, which is what a boot-path reader
   wants. **Tebako-written images carry NO seekable containers — the
   recipe sets `defaults.seekable_drops = false` on BOTH write sites
   (`tfs-cli mkimage`, `tebako-cli press`).** This is a runtime-floor
   compatibility rule, not a preference: limnifs-write 0.3.67 switched
   seekable containers from LMSK v1 to LMSK v2 (per-frame BLAKE3
   commitments), and every runtime line published earlier embeds a
   reader that rejects the v2 footer — a >1 MiB drop written by a
   current CLI failed to materialize on those runtimes (an lxml
   `etree.so` payload check stops at the footer). Images must stay
   readable by the oldest runtime line the product supports; monolithic
   drops carry no versioned container. The reader STILL serves foreign
   LMSK containers frame-bounded; tebako#464's bounded cost on
   tebako-written images comes from the SIEVE drop cache (each drop
   decodes whole once and is cached).

A payload written outside these constraints is not rejected by the
tooling — it is simply below the recipe's guarantee.

## 6. The writer path

- **`tfs mkimage [--format dwarfs|limnifs] [--align-extents] <srcdir> -o <img>`** —
  in-process via `limnifs-write` (`write_directory`) for limnifs, the
  dwarfs-t `Writer` for dwarfs; the same rule for both: no `limni` /
  `mkdwarfs` binary, no PATH lookup, no shell-out. **`limnifs` is the
  default format** — the `--format` flag is optional and selects dwarfs
  only when given explicitly. The DwarFS writer is the `tfs` crate's
  `write_dwarfs_image` (behind `backend-dwarfs-t`): in a build without
  the legacy feature `--format dwarfs` answers the named `ENOTSUP`
  (§5a), and `--format limnifs` is the whole of the default surface. The spec 03 §7 `tree_hash` stamping is
  format-neutral (the staged hardlink mirror ahead of writer selection)
  and applies unchanged; output replacement keeps the mkdwarfs `--force`
  parity. The unsupported-format named error lists the supported set
  (`dwarfs, limnifs`).
- **`tebako press [--format dwarfs|limnifs] [--align-extents]`** (shipped in v0.2.0;
  **default `limnifs`**) — routes the packager's image build
  (`crates/tebako-cli/src/image.rs`) through the chosen writer and stamps
  the app-image slots with the matching `format_id` hint (5 limnifs / 1
  dwarfs) at the stitch sites (single press, suite press, deploy).
  Nothing else about press changes. Dwarfs remains a first-class
  explicit opt-in (`--format dwarfs`) and a supported read backend
  forever — existing dwarfs packages, runtimes, and payload artifacts are
  untouched.
- **The incremental press lane (spec 55 §5) sits beside the writer, not
  inside it:** `tebako press --incremental-from <old-artifact>
  [--delta-out <dir>]` presses the image exactly as this section says
  and then emits a signed image delta from the previous artifact to the
  package it wrote (`tebako delta create|apply|verify`). The chunker
  (`tpkg::cdc`) cuts the writer's OUTPUT bytes by content-defined
  boundaries; the writer's packing is untouched, and no image carries
  chunking metadata.
- **The path-index attachment (limnifs only, §10):** after assembling the
  writer's manifest + slabs, the writers hand the image to
  `tfs::backends_limnifs::attach_path_index` — the single owner of the
  side table — which appends the `TPIDX01` section (`--align-extents`
  selects the aligned extent copies). The writer's own bytes are never
  modified. Dwarfs images carry no side table. `tebako press` attaches
  the section only when the target runtime line reads it (§10.1's
  runtime floor); below the floor the press output is the writer's own
  bytes, which every published runtime reader opens.
- **Format-neutrality of the manifest (orthogonality law):** the
  in-image payload manifest (spec 03) declares identity / provides /
  requires and NEVER names an image format; runtime-role stays out of
  the format axis (4 remains the wart); entrypoint resolution (spec 17
  §1) resolves against the first `--tebako-image` mount regardless of
  backend. Payload artifacts in the store stay `.tfs`-named and
  byte-identical with the registry artifact (spec 05) — `.lim` is the
  limnifs ecosystem's own extension, not the store's.

## 6b. Rationale: why LimniFS is the default (normative)

The default image format is the one every payload takes when the operator
says nothing, so the default must be the format with the least toolchain
exposure, the least build cost, and no loss of capability. LimniFS meets
that bar and dwarfs-t does not; the reasons, in order of weight:

1. **The default path is pure Rust** (`#![forbid(unsafe_code)]`, zero
   system dependencies). Reading AND WRITING the default format needs no
   C++ toolchain, no vcpkg, no cmake — spec 00 laws 1/3 in their
   strongest form. Since tamatebako/tebako#1451 that is the DEFAULT
   FEATURE SET too (§5a): the C++ toolchain exposure is opt-in
   (`legacy-backends`), a default product build carries no C/C++ image
   backend, and a DwarFS/SquashFS/zip/tar image in such a build answers
   the named `ENOTSUP` — never a silent re-route. A consumer that must
   read legacy artifacts (the legacy CI leg, an operator rebuilding with
   `legacy-backends`) keeps the old readers byte-for-byte.
2. **Build wall-clock and reproducibility.** The dwarfs-t vcpkg ports are
   the CI cost driver (per-target C++ cross-compilation); `limnifs-core`
   / `limnifs-write` compile everywhere Rust compiles and resolve from
   crates.io with semver-pinned versions — the default path never
   consumes an unpinned source tree. (CARVE-OUT LIFTED 2026-08-23: the
   limnifs#189 `shared_inline` knob shipped in limnifs 0.2.57, the
   limnifs deps resolve from crates.io semver-pinned at 0.2.57, and the
   workspace `[patch.crates-io]` block that redirected `limnifs-write`
   to the `tamatebako/limnifs` `tebako-floor-gate` fork is deleted.)
3. **Content-addressed storage.** Every drop is `BLAKE3(plaintext)`:
   image-internal integrity, dedup across and within images, and the
   structural delta-update story (§7) come from the format, not from
   bolted-on machinery.
4. **Read efficiency.** Decompression is on-demand and per content class;
   inline drops serve small files straight from the metadata blob with no
   slab access (§4).
5. **Unambiguous detection.** The strong `LMFS` magic is disjoint from
   every existing probe arm (§3) — no heuristic, no misclassification.
6. **Nothing else changes.** The orthogonality law holds (`format_id`
   answers only "how do I read these bytes"); payload artifacts stay
   `.tfs`-named and byte-identical with the registry artifact (spec 05);
   existing dwarfs packages and runtimes are untouched; a limnifs payload
   on a limnifs-less runtime fails closed with the named `ENOTSUP` (§5) —
   never a silent re-route to another writer's format.

## 7. Roadmap hooks (recorded, NOT committed)

Each hook names its owning spec; none is a commitment of this spec.

- **BLAKE3 CAS ↔ spec 03 §7 `tree_hash`.** `tfs-merkle-1` (SHA-256,
  tpkg-owned) stays THE `tree_hash` for every backend. LimniFS's
  `ManifestRoot` (BLAKE3 over section hashes) is image-internal identity;
  a future spec-03 addendum may admit hash-algorithm agility. Recorded.
- **Merkle + Ed25519 ↔ spec 09.** Package-level trust stays the tpkg
  chain (trailer digests + OpenPGP). LimniFS image-internal signatures
  would be an additive inner evidence layer, not a replacement. Recorded.
- **ENC ↔ spec 10.** Tebako's `EncBackend` stacks over limnifs unchanged
  (transforms law). LimniFS's own AEAD representations (aead id ≠ 0) are
  an image-format concern: a mount of a self-encrypted image without key
  support fails `ENOTSUP` by name (§4). Tebako-side encryption stays the
  spec-10 transform. Recorded.
- **Remote locators (http / s3 / ipfs) → a future streaming spec.**
  Fetch-on-access, cache, and jail interaction are undesigned; the first
  adapter mounts LOCAL bytes only (§4's four mount-source kinds).
  Recorded.
- **Delta updates via content-addressed dedup.** `DropId` sharing across
  image versions makes payload delta updates structural rather than
  bolted-on; their re-entry criteria are unchanged,
  as is the store's byte-identical rule. Partly realized: the transfer
  half ships as the image delta (spec 55 — content-defined chunks over
  the writer's output bytes, a signed delta carrying only the chunks the
  new image has and the old one lacks); the packing half (the writer
  accepting a previous chunk index and skipping unchanged drops) stays
  recorded, NOT committed. Recorded.

## 8. Parity and acceptance

**Golden expectations** (spec 00 invariant 8) — the dwarfs backend is the
parity oracle. Same tree in → same logical VFS answers out; byte-identity
is per-backend, semantics are shared (the backend-pair parity class):

- `stat`/`readdir`/`pread`/`read_link` semantics per §4, including mtime
  truncation (limnifs `mtime_ns` → `RawStat` seconds), direct-children
  readdir, EOF clamping, and the symlink rules of spec 11 §9.
- The write gate and jail gate behave identically
  (`has_entry_or_children` = the stat answer; covered-but-not-held paths
  fall through, policy-gated).
- Mount modes: RO default; COW stacks (backend-agnostic composite);
  RW → `ENOTSUP`.
- **Format-evolution proof:** limnifs 0.3.0 evolved the image format
  **incompatibly in place** (limnifs#192 — the seekable-container
  layout IS the v1 format now; there is no "v2". Readers on the new
  line reject pre-flip bytes at mount-open, verified EINVAL, never a
  mis-read). Tebako rides the flip **atomically**: one release (v0.3.0)
  moves the reader and both writers to the new line together, and every
  cached artifact's trust anchor stays its sha256 sidecar — a
  stale-format cache entry fails closed at mount and is re-fetched by
  digest, never mis-read. The committed fixture pair pins both sides:
  `limnifs-preflip.lmfs` (FROZEN pre-flip bytes; the test asserts
  fail-closed at mount-open — its generator is retired because the
  pinned writer can no longer emit the old layout) and
  `limnifs-slab-v1.lmfs` (the v1 layout; regenerates with the pinned
  writer, and every reader change MUST keep mounting it with identical
  `stat`/`readdir`/`pread` answers). A future incompatible evolution
  repeats this doctrine: frozen old fixture + fail-closed test + new
  live fixture + atomic release.

**Done means** (one stacked change set, in the owning crates only):

1. `crates/tpkg`: `TPKG_FORMAT_LIMNIFS = 5`; the validation bound admits
   5 with the C99-reference deviation documented (§2); golden vectors
   extended. `crates/tebako-info`: hint and label surfaces (§2).
2. `crates/tfs`: `backends_limnifs` behind `backend-limnifs`; the
   detection arm (§3); the three mount constructors wired (§4); the
   `backend-*` feature family with per-product defaults (§5); the
   compiled-out `ENOTSUP` path tested.
3. Writers: `tfs mkimage --format limnifs` and
   `tebako press --format limnifs` (§6), with the named-error surfaces
   updated.
4. Contract + parity suites: the backend contract suite runs against
   limnifs; the backend-pair golden class vs dwarfs is green; no
   regressions in existing backends.
5. e2e: a payload pressed `--format limnifs` boots through the runtime
   driver and runs its entrypoint; the boot-smoke syscall surface passes
   against the limnifs-mounted payload; `tebako inspect` reports the
   format as `limnifs` and the hint as `5`.

## 9. The decompressed-block cache (added 2027-01-01, tebako#1442)

`steady.io.throughput` measured 0.36× native because every read of a
slab-backed drop decompressed into a per-process buffer and every
process on the machine repeated the work: the limnifs-core drop and
frame caches (`CachedSlabStore`) are per-process, opaque, and gone at
exit. §9 adds one cache IN FRONT of the slab engine
(`crates/tfs/src/block_cache.rs`), keyed by content and shared across
processes, so a decompressed block is produced once per machine.

### 9.1 The key: `(image digest, block index)`

- **Block.** A fixed plaintext grid over each drop's decompressed
  bytes: `BLOCK_BYTES` = 256 KiB — the seekable container's frame size,
  so a block never spans more frames than the read window that touches
  it and §4's bounded-window rule (tebako#464) holds. A drop smaller
  than one block is one block (the tebako writer's usual 8 KiB-drop
  shape therefore caches whole drops).
- **Image digest.** The image's own content identity: the manifest's
  `metadata_reference` hash (BLAKE3 over the inline metadata blob),
  already verified at mount-open — the namespace costs nothing to
  compute, and a content change changes the digest.
- **Block index.** The dense enumeration of the image's blocks in slab
  ordinal and record order, built from the same records mount-open
  already parses. The table is a function of the image bytes alone, so
  two processes opening the same image compute the same key for the
  same plaintext (§9.6).

A block is a whole drop exactly when the drop's plaintext length is at
most one block and the block starts at offset 0; such a block's content
digest is the drop's own `DropId` (BLAKE3 of the plaintext, the
format's content address), which is what a fresh decode is checked
against.

### 9.2 Storage: one slot table, shared or private

One fixed-geometry slot table per image, in a mapping — never two
copies, so `TEBAKO_BLOCK_CACHE_MAX` bounds the cache's resident bytes
once:

```text
[region header 4 KiB: magic "TBKBLK01", version, slot_size,
 slot_count, image digest (32 B)]
[slot descriptor × slot_count, 64 B each: state, len, block index,
 generation, payload digest (32 B)]
[slot payload × slot_count, slot_size B each]
```

- **Shared region** (`TEBAKO_BLOCK_CACHE_SHARED=1`, the default):
  POSIX `shm_open` (`/tb<16 hex>` — inside macOS's 31-byte name limit),
  Windows a named section (`Local\tb<16 hex>`) — so a second process
  on the machine attaches and reuses blocks without decompressing.
- **Anonymous mapping** (the fallback, and `TEBAKO_BLOCK_CACHE_SHARED=0`):
  the same table over private mmap memory. WASI has neither mapping;
  there the cache is inert.
- **Geometry is a function of the image and the budget**: `slot_size` =
  the image's largest block (64-byte aligned), `slot_count` =
  `max_bytes / slot_size` (clamped to `MAX_SLOTS`). A region whose
  header names another geometry or another image is never used (§9.5).

**Slot protocol** (every transition a compare-and-swap; cross-process
correctness never rests on a lock):

```text
EMPTY ──claim──► WRITING ──release store──► READY ──evict/reject──► EMPTY
                    │                          │
                    └── the writer fills the  └── a reader loads READY
                        payload in place          with acquire, then reads
                                                  the descriptor + payload
```

A reader validates `state == READY && block index && len` on every use;
on the shared region it also re-verifies the payload's digest (§9.4). An
eviction claims its victim with `READY → WRITING` (a peer's rewrite is
never clobbered); a failed swap skips to the next victim.

### 9.3 Eviction and the budget

- `TEBAKO_BLOCK_CACHE_MAX` (default `64M`, the limnifs-core drop cache's
  own default; `0` disables the cache) bounds **per image** the
  plaintext the slot table holds. The region's descriptor table is
  metadata outside the budget (64 B per slot).
- Eviction is an in-process LRU over the slot table: a hit moves the
  slot to the head; a fill with no free slot evicts the tail and calls
  `madvise(MADV_DONTNEED)` on a private mapping so the pages return to
  the OS (the resident-set budget of spec 27's `memory.rss.peak`).
- The optional disk tier (`TEBAKO_BLOCK_CACHE_DISK=1`, default off)
  keeps `<tebako home>/cache/blocks/<image>/<index>.blk`
  (`TEBAKO_BLOCK_CACHE_DIR` overrides the root,
  `TEBAKO_BLOCK_CACHE_DISK_MAX` its budget, default `256M`, pruned
  oldest-first), written tmp+rename and read digest-verified.

### 9.4 Correctness never depends on the cache

- **The digest is computed at fill and checked on read.** A private
  mapping is written only by its own process, so the fill's digest
  stands. A shared region can be written by a peer and the disk tier by
  anything, so both re-verify the payload's BLAKE3 against the recorded
  digest on every read — and against the drop's `DropId` when the block
  is a whole drop.
- **A failing block is rejected, not trusted**: emptied (`READY → EMPTY`
  by compare-and-swap), counted (`rejected`), traced (`blockcache`
  `reject`, spec 25), and the read decodes the block again. A corrupted
  cached block costs a decode, never a wrong byte.
- **A fresh decode that disagrees with the image's commitment is served
  uncached** (a whole-drop block whose BLAKE3 is not the drop's
  `DropId`): the caller's decoder stays the authority, and the block is
  not cached.
- **Every cache failure degrades to the direct path**: no mapping, a
  peer's geometry disagreement, a bogus header, a full disk, a
  permission error, an unknown drop — the read takes §4's
  `decode_drop_window` path unchanged. The cache can be wrong about
  nothing, because it holds only plaintext the image already commits to.
- **Reads are slices of resident blocks**: a hit copies the requested
  window straight out of the block into the caller's buffer — no
  per-read allocation, no intermediate buffer, no decode (§4's
  `drop_window` allocates one window buffer per call on the direct path;
  §9 keeps the window copy but no second copy and no decode).

### 9.5 Configuration and degradation (`TEBAKO_BLOCK_CACHE_*`)

| variable | meaning | default |
|----------|---------|---------|
| `TEBAKO_BLOCK_CACHE_MAX` | byte budget per image (`64M`, `4096`, `1G`); `0` disables | `64M` |
| `TEBAKO_BLOCK_CACHE_SHARED` | `1`/`0`: prefer the machine-wide shared region | `1` |
| `TEBAKO_BLOCK_CACHE_DISK` | `1`/`0`: enable the on-disk tier | `0` |
| `TEBAKO_BLOCK_CACHE_DIR` | the disk tier's root | `<tebako home>/cache/blocks` |
| `TEBAKO_BLOCK_CACHE_DISK_MAX` | the disk tier's byte budget | `256M` |

A malformed value is ignored with a `TEBAKO_DEBUG` warning and the
default stands: the cache never gates a run (spec 00 §9's named-error
law is about reading images; a cache knob is an optimization hint, and
its failure mode is the uncached path). Under `cfg(test)` the `shared`
default is OFF unless the variable is set — the seam that keeps the
suite from littering the machine's shared memory; the cross-process
tests opt in.

### 9.6 Observability (spec 25, spec 40)

Counters, exposed on the process cache
(`tfs::block_cache::counters`) and captured for tests:

| counter | meaning |
|---------|---------|
| `hits`, `hits_memory`, `hits_shared`, `hits_disk` | reads served from a tier |
| `misses` | reads that needed a decode |
| `decompressed`, `decompressed_bytes` | blocks / plaintext bytes decoded |
| `decompress_nanos` | time inside the decoders |
| `served_bytes` | bytes handed to callers |
| `rejected` | cached blocks rejected by digest and re-decoded |
| `evictions` | blocks evicted |

- **Trace** (spec 25 §2): op `blockcache`, verdicts `config` (a block
  cache opened for an image: `slot_bytes`, `slots`, `blocks`, `shared`,
  `disk`; path = the image's 16-hex tag), `reject` (`block` = the
  rejected block index), `summary` (the counters, emitted at a
  backend's unmount by the process-global cache and by
  `tfs::block_cache::emit_summary`).
- **Journal** (spec 40): one `block-cache` line — `hits`, `misses`,
  `decompressed`, `bytes`, `rejected` — written by
  `tfs::block_cache::journal_summary` at a read command's end
  (`tfs cat`, `tfs extract`), where path operations are safe.

### 9.7 Acceptance

1. **Byte identity**: for every window, the cached backend answers the
   same bytes and lengths as the cache-off backend (unit tier:
   `the_block_cache_collapses_repeated_reads_without_changing_a_byte`).
2. **Bounded decode work**: a repeated sweep decodes no block again
   (`decompressed` unchanged, `hits` grows).
3. **Cross-process reuse**: a second process over the same image digest
   serves the block with `hits_shared >= 1` and `decompressed == 0`
   (`a_second_process_reuses_the_shared_block` re-executes the test
   binary as the child).
4. **Poison**: a corrupted cached block (shared region or disk tier) is
   rejected by its digest and re-decoded; the served bytes are right.
5. **LRU**: with the budget smaller than the working set, the least
   recently used block is evicted and re-decoded, the touched ones are
   not.
6. **No cache-only regressions**: the §4 regression classes
   (`windowed_reads_of_a_seekable_drop_decode_only_covering_frames`,
   `sequential_chunked_reads_decode_each_drop_once`) still pass on the
   shipped path.
7. **Measurement**: the `steady.io` axis has a measurement note
   (spec 27 §14); the covenant bound moves only after a published run.
## 10. The path-index side table and the POSIX map tier (tebako#1443)

The metadata blob is a flat inode list plus directory nodes; a path
lookup is a tree walk over it. Mount-open builds the walk's maps once
(tebako#1057), but that is an O(N) press-in-every-process cost, and
`readdir` still resolves each directory node by hash. The path index
bakes the answers once, at press time.

### 10.1 Ownership boundary (normative)

`TPIDX01` is a **tebako product section**, never a limnifs format
section — `limnifs-core` / `limnifs-write` (external crates) cannot
emit it, and both stay byte-for-byte unchanged. The product's image
assembly step appends it after the last slab:

```text
[manifest header][feature flags][metadata_reference][slab_index]
[history][slab 0 (LIM1…)][…][path index (TPIDX01…)]
```

The section owner is one module: `crates/tfs/src/path_index.rs` (wire
format, encode, parse, probe). Its producer is one function
(`attach_path_index`), called by both writers (§6). A reader that does
not know the section sees trailing bytes after the last slab and
refuses the image by the limnifs reader's own rule — tebako's reader is
the only one that accepts them.

**The runtime floor (normative, press-time).** That refusal is a real
mount-open failure: every runtime line published before the reader
landed EINVALs an indexed image on the payload mount. `tebako press`
therefore attaches the section only when the target runtime line is at
or above `PATH_INDEX_RUNTIME_FLOOR` — one constant owned by
`tebako-resolve` (the first runtime line whose reader accepts the
table), which the press flows into the image build. A below-floor press
emits the writer's own bytes: no side table, lookups by the metadata
walk (§10.4), byte-compatible with every reader ever published. The
floor is also why `--align-extents` (whose extent records live in the
table) is a NAMED refusal for a below-floor line, naming the floor —
never a silently dropped flag. `tfs mkimage` has no runtime line in
hand and mounts its images with the same tool version that wrote them;
it keeps emitting the table.

### 10.2 The format (version 1, little-endian)

Header (160 bytes): magic `TPIDX01\0`; version `1`; flags (bit 0 = the
image carries aligned extents); `entry_count`, `bucket_count` (power of
two, ≥ 1), `buckets_off`, `entries_off`, `names_off`, `names_len`,
`children_off`, `child_count`, `extents_off`, `extent_count` (all u64);
`root_inode`, `inode_count` (the metadata blob's inode count the index
was built against); `section_len` (u64, total section bytes — trailing
bytes fail closed); reserved; and a 32-byte BLAKE3 checksum over the
tables with the checksum field itself zeroed.

Then, in canonical order: `bucket_count` × u32 entry indices
(`0xFFFFFFFF` = empty, open addressing with linear probing, the probe
hash FNV-1a 64 over the path bytes); `entry_count` × 48-byte entry
records (`name_off`, `name_len`, `path_hash`, `inode_number`,
`inode_index` — the position in the metadata blob's inode array,
`child_off`, `child_count`, `extent_index`, reserved); the names blob;
`child_count` × 12-byte child records (`name_off`, `name_len`,
`is_dir` — the writer's directory order, which is the `readdir` order);
`extent_count` × 16-byte extent records (`image_offset`, `len`).

Every path key is the Backend convention: relative, `/`-separated, `""`
for the root. The index carries NO extent lists of its own beyond the
map-tier records: the authoritative slice map stays the inode's
`ContentHandle::SliceMap`, reached in O(1) via `inode_index` — one
owner per concept (spec 00 invariant 10).

### 10.3 Page-aligned extents and `--align-extents`

An extent record names `[image_offset, image_offset + len)` — 64 KiB
aligned (the superset of every POSIX page size: 4 KiB x86, 16 KiB
Apple Silicon, 64 KiB Linux arm64; the constant is pinned in the format
so the image bytes never depend on the press host's page size) — whose
bytes are byte-identical with the file's content. Two kinds:

- **in-place** — a store-codec, plaintext, non-seekable, dictionary-free
  drop already sitting at an aligned image offset (no copy);
- **appended** (`--align-extents`) — the writer-side assembly appends a
  page-aligned verbatim copy of every regular file at least 4 KiB long
  that has no in-place extent. Opt-in: the copies add image bytes (up to
  ~2× for an incompressible payload). The external writer cannot place
  drops at chosen offsets, so the alignment lives in the product's
  assembly step, never in a format change.

### 10.4 Mount-open and lookup

- A resident open that finds the magic after the last slab parses the
  section, verifies the checksum, validates every record's references
  (pure integer work, no hashing), and requires `inode_count` /
  `root_inode` / the `""` key to agree with the metadata blob — a
  disagreement is `Corrupt` (EINVAL). An unknown version is `ENOTSUP`
  (named, never a silent walk behind a broken table); any structural
  violation or a trailing-byte mismatch is EINVAL.
- With the index: `stat` / `pread` / `read_link` resolve a path by one
  hash probe to `inode_index`, then read `blob.inodes[inode_index]` (the
  entry's `inode_number` must match the inode record, else EIO);
  `readdir` answers from the entry's child range. The open builds NO
  `path → inode` map and no directory-node hash map.
- Without the section (every pre-index press, every foreign limnifs
  image): the metadata walk, byte-for-byte as before.
- The sourced (lazy, spec 39) open tolerates the section's magic after
  the last slab and resolves by the walk (the byte source's budget is
  the law there).

### 10.5 The POSIX map tier

`Backend::map_extent(path)` returns the image extent when one covers the
whole file (`offset` aligned, `len == stat.size`), else `None`. The COW
composite declines for a path its overlay holds or whiteouts (delegating
otherwise — untouched base files keep their extent); the ENC transform,
the union composite (members come from different archives), and every
non-limnifs backend decline. `None` is the named fallback to the
materialize (read-and-fill) tier.

`crates/tfs/src/map_tier.rs` wraps the read-only `MAP_PRIVATE` mapping.
The preload shim's `mmap` interpose (POSIX: linux `mmap`/`mmap64`,
macOS `mmap`) asks the engine first (`tebako_fs_map_extent` C ABI):
when a page-aligned extent covers `[offset, offset + len)` of the fd's
file it maps the ARCHIVE FILE directly at `region_offset + extent.offset
+ offset`; otherwise (no index, unaligned, compressed/inlined content,
an overlay copy, a union, an unaligned request, a range past the
extent) it keeps the anonymous pre-filled mapping. Both tiers answer
the same bytes. Windows keeps the materialize tier (spec 43 §2).

**Limits (named, never silent):** the map tier serves read-only
mappings of whole-extent windows; a COW-modified or ENC-encrypted file,
an inline/compressed file, a union-mounted file, and any mapping whose
range exceeds its extent fall back to the materialize tier. The extents
cost image bytes only when `--align-extents` is requested.

### 10.6 Surfaces

- `tebako inspect --index` reports whether an image carries the index
  (human line `path index: present (N entries, C children, E
  page-aligned extents, B bytes)` / `path index: absent (resolves by
  the metadata walk)`; per slot for a package). `--json` always carries
  the `path_index` object (`present`, `entries`, `children`, `extents`,
  `bytes`).
- `tfs info --backend-json` carries the `path_index` block and the
  `PATH_INDEX` section span.

### 10.7 Parity and acceptance

- Indexed and non-indexed images answer identically: `stat`, `readdir`
  (order included), `pread`, and `read_link` over the same tree,
  including error errnos. A pre-index image keeps working unchanged.
- A corrupt, truncated, re-versioned, or blob-disagreeing index fails
  closed at mount-open (EINVAL / ENOTSUP).
- `--align-extents` output: every extent `offset % 65536 == 0` and the
  mapped bytes equal the read path's bytes; the mapping follows the COW
  overlay (a modified file falls back, an untouched one keeps its
  extent).
- The performance acceptance (stat/open p50 ≤ 1.2× native on the FS
  microsuite; an `mmap-heavy` covenant workload running with the map
  tier) is a fleet measurement: the `python-mmap` workload is declared
  in `benchmarks/suite-runtime.yaml` (spec 27 §10.2); the covenant cell
  and the stat/open bound land with a measured leg, never an invented
  number.
