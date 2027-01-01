# Data payloads (data slices)

A **data slice** is an ordinary `.tfs` payload whose manifest declares
`kind: data`: a read-only dataset (font catalog, GIS tiles, OSM extract,
ISO corpus, ML weights, a SQLite file) with **no interpreter and no
entrypoint**. It mounts into ANY dynamic process through the preload
interposition shim — no extraction, no FUSE, no tebako runtime in the
picture.

Normative details: spec 03 §2.2 (the `kind: data` manifest and the press
mode), spec 17 §2.1 (the mount grammar and the `TEBAKO_MOUNT` grant),
spec 07 §8 tier 1 (the preload delivery), spec 22 §6 (the documented
interface), spec 39 §9 (lazy entries).

## 1. Press a slice

```sh
# a directory becomes the slice's tree
tebako press --data ./fonts --mount /usr/share/fonts -o fonts.tfs

# a single file lands at the slice's root under its basename
tebako press --data ./weights.bin --mount /models/weights -o weights.tfs
```

What the press writes:

- a bare `.tfs` (LimniFS by default; `--format dwarfs` is the explicit
  opt-in) whose `/__tpkg__/manifest.yaml` is a `kind: data` manifest:
  `provides.mount_semantics.suggested` is the `--mount` value,
  `capabilities` is exactly `{exec: false, read: true}`, the digests are
  the normal payload block (`tree_hash` stamped by the image build,
  spec 03 §7);
- name = the output file's stem, version = the reproducible press stamp
  (`SOURCE_DATE_EPOCH` is honored, so two presses of one tree at one
  epoch are byte-identical).

`--mount` records a **suggestion** only. What exposes the slice at a
guest path is the launcher's mount grant below.

Refusals are named: `--mount` must be an absolute guest path, the
application-press flags (`-r/-e/--engine/--mode/--compose/--sign/…`) do
not combine with `--data`, and a source tree that already carries a
`__tpkg__/manifest.yaml` is refused (the verb authors the slice's
manifest; it never discards yours).

## 2. Mount a slice into any binary

```sh
# the wrapper: sets the preload env and execs the command (no shell)
tebako exec --mount ./fonts.tfs:/usr/share/fonts -- fc-list : family

# the env form, for a process you launch yourself
DYLD_INSERT_LIBRARIES=libtfs_preload.dylib \
  TEBAKO_MOUNT="$PWD/fonts.tfs:/usr/share/fonts" \
  fc-list : family
# (linux: LD_PRELOAD=libtfs_preload.so)
```

`TEBAKO_MOUNT=<slice>:<guest-path>[:ro]` is the data-payload spelling of
the preload mount env; it shares the grammar, parser and mount table with
`TEBAKO_TFS_MOUNTS` (spec 17 §2.1). Multiple entries are comma-separated,
and repeatable `--mount` flags compose in the wrapper:

```sh
tebako exec --mount ./fonts.tfs:/usr/share/fonts \
            --mount ./tiles.tfs:/data/tiles \
            -- gpkg-ls /data/tiles
```

Reads are served from the image through the in-process TFS engine:
`stat`/`open`/`read`/`readdir`/`mmap`/`fopen` all see the slice with no
extraction. The slice is **read-only by construction**: an
`open(O_WRONLY|O_CREAT)`, a `fopen("w")`, an `unlink` or a `rename`
inside a held tree — an in-image file or directory — fails `EROFS` (and
`access(path, W_OK)` answers `EROFS` too). A path with no existing
in-image ancestor is a host path (the spec 08 passthrough): under `open`
it stays a host write, under `deny` it is the named `EACCES` refusal. `:ro` is the only access the grammar accepts — `:rw` is a
named refusal at launch/init, never a silent downgrade:

```sh
tebako exec --mount ./fonts.tfs:/usr/share/fonts:rw -- fc-list
# Error: invalid mount spec: access 'rw' in "./fonts.tfs:/usr/share/fonts:rw"
#        is not supported — mounted images are read-only (the :ro form is the only access)
```

`tfs exec` mounts the same slices through the same launcher:

```sh
tfs exec ./fonts.tfs:/usr/share/fonts -- fc-list : family
```

The preload shim is a tier-1 delivery for **dynamic** binaries (macOS and
linux-gnu first-class; Windows is future work). A static binary has no
interposition point (spec 07 §8 tier 2); platform binaries under macOS
SIP strip `DYLD_*` and see the host only.

### Without a grant the path is invisible

The mount declaration **is** the grant: the launcher exports it, the
shim's child-env contract re-asserts it across spawned children, and
nothing else can add a mount (a payload mutating its own `TEBAKO_*`
environment does not widen its namespace). A guest path nobody granted
is simply an ordinary host path:

- under the default `open` policy: the host lookup answers `ENOENT` (no
  content leaks — the slice bytes are never on the host);
- under `TEBAKO_JAIL=deny`: the jail's named `EACCES` refusal.

The jail keeps governing the host axis as always; a tight run grants the
one working directory it needs and the slices it declares:

```sh
tebako exec --mount ./fonts.tfs:/usr/share/fonts \
            --jail "deny;$HOME/work:/work:rw;@/work/input.csv" \
            -- font-query /usr/share/fonts /work/input.csv
```

## 3. Serve static assets from a (signed) slice

```sh
# 1. press the site tree into a slice
tebako press --data ./site --mount /var/www --exclude '*.map' -o site.tfs

# 2. sign it (detached OpenPGP signature beside the image) and write the
#    transport anchor
tebako sign --key <keyid> site.tfs        # site.tfs.asc (+ site.tfs.sha256)

# 3. verify before serving
tfs info --verify --require-signed site.tfs

# 4. serve: any static file server (python3, nginx-style), reading the
#    site straight out of the slice — nothing is unpacked to disk
tebako exec --mount ./site.tfs:/var/www -- \
  python3 -m http.server --directory /var/www 8000
```

The trust surface is the ordinary payload one: the `.sha256` sidecar is
the transport anchor (spec 05), the detached `.asc` is verified against
the local keyring by `tfs info --verify` (spec 15 §5), and an unsigned
slice stays first-class with its loud warning (spec 09). The served
bytes are the image's bytes — a read-only mount means the server cannot
mutate its document root.

## 4. Open a large dataset while fetching only touched blocks

A data slice can be a LAZY_SEEDING entry exactly like a runtime env
image (spec 39): the image file is absent, a `<image>.lazy.json`
descriptor beside it names the origin and the whole-file digest, and the
origin serves `<image>.blksum.json` (the per-block-group digest anchor).
`TEBAKO_MOUNT` state-detects that entry the same way the driver does:

```sh
# 4 GB dataset slice, lazily seeded into the store entry (the registry /
# install flow writes the descriptor; see spec 39 §5)
tebako exec --mount /store/payloads/osm/2026.1.tfs:/data \
  -- gdalinfo /data/planet.osm.pbf
```

Only the block groups the process actually reads are fetched into the
entry's block cache — opening a 4 GB slice and touching one tile fetches
one group, not the image. Two operators' knobs apply unchanged:

- `TEBAKO_OFFLINE=1` — cached groups serve, a miss is the named error on
  the touching read (no fetch);
- `TEBAKO_TRACE=<file>` — the spec 25 interception bus records every
  mount and VFS decision, so the fetched-group proof is observational
  (the block cache's `<image>.tfs.blocks/` directory holds the seeded
  groups).

The lazy promise is checked by the same machinery as for runtime images:
a whole-file read would seed every group; a touched read seeds strictly
fewer (`libtfs-preload`'s `tests/data_mount.rs` asserts the seeded set
against the group count).

## 5. Inspect a slice

```sh
tebako inspect --data fonts.tfs
```

```
image: /path/fonts.tfs
  kind: data  name: fonts  version: 2026-01-01T00:00:00Z
  mount: /usr/share/fonts  (suggested)
  capabilities: read-only (exec: false, read: true)
  signing: unsigned
  size: 1.4 MiB (1468006 bytes)
  entries: 212 files, 17 directories, 0 symlinks (1301442 bytes of content)
  digests: blob_sha256 00000000…  tree_hash sha256:9c37…
```

The census counts the slice's CONTENT — the top-level `__tpkg__/` metadata
block is excluded, exactly as the tree hash excludes it (spec 03 §7).
`--json` returns the spec 15 payload document with an added `data` block
(`mount`, `read_only`, `files`, `directories`, `symlinks`,
`content_bytes`). `--data` describes `kind: data` images only — an image
of another kind is a named refusal (exit 65) that names what it is.

## 6. What does not change

- The slice is an ordinary payload: same image formats, same manifest
  model, same digests, same trust surface, same store layout.
- The mount table is the one TFS mount table: longest-prefix dispatch,
  union on repeated mount points, unmount-everything on failure.
- COW/ENC overlays remain Rust-TFS-only (spec 24); a data mount is
  read-only at the VFS (a write is `EROFS`).
- Jails remain host-axis policy: the mount grant decides what a slice
  exposes, the jail decides what the host exposes.
