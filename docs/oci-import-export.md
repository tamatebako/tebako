# OCI import and export — migrating to and from tebako payloads

Normative spec: `docs/spec/38-oci-distribution.md` §15 (this guide is the
how-to; the spec is the contract).

Tebako payloads travel as standard OCI artifacts. Two verbs carry the
migration path:

- `tebako oci import` — a **foreign OCI image**, a **PyInstaller one-file
  archive** or an **AppImage** becomes a payload `.tfs` slice (LimniFS,
  the default format) with a generated in-image manifest at
  `/__tpkg__/manifest.yaml`. The payload-artifact lane also imports a
  tebako payload artifact straight back into a slice.
- `tebako oci export` — a payload `.tfs` (or a pressed package) is written
  as its §3 OCI artifact in an OCI image layout, with `--referrers`
  attaching the payload's SBOM as an OCI v1.1 referrer and `--sign`
  adding the signature siblings.

Neither verb shells out: tar, gzip, zlib, LimniFS, hashing and manifest
rendering are all in-process.

## Import a container image

```sh
# a build's OCI layout directory (docker buildx --output type=oci, etc.)
tebako oci import --image ./image-layout --out hello.tfs

# the same layout as a tar or tar.gz archive
tebako oci import --image hello-image.tar.gz --out hello.tfs
```

What the importer does:

1. Reads the layout through the OCI image-layout reader (every blob's
   digest and size verify).
2. Selects the OCI image manifest, reads the image config and applies the
   layers **in manifest order** into a staging tree: `dir/.wh.<name>`
   deletes `dir/<name>`, `dir/.wh..wh..opq` empties `dir` (the OCI layer
   whiteout rules).
3. Maps the image config's `Entrypoint`/`Cmd` to the manifest's
   entrypoint and `args_default`, `Env`/`WorkingDir` to
   `identity.annotations` (`oci.env`, `oci.working_dir`).
4. Authors `/__tpkg__/manifest.yaml` and images the tree with the press
   recipe (`limnifs`) — the tree hash is the imager's.

```sh
# derive the identity and entrypoint explicitly
tebako oci import --image ./image-layout --out hello.tfs \
  --name hello --version 1.2.3 --entry /usr/local/bin/hello

# the machine-readable report
tebako oci import --image ./image-layout --out hello.tfs --json
```

The JSON document carries `name`, `version`, `sliceSha256`, `treeHash`,
the `entrypoint {name, path}` and `notes[]`.

### Entrypoint semantics

- `Entrypoint` + `Cmd` when `Entrypoint` is declared; `Cmd` alone
  otherwise (with no ENTRYPOINT the first Cmd element is the program).
- `argv[0]` must resolve to a file in the applied tree: an absolute path
  as-is, a bare name searched in `/`, `/bin`, `/usr/bin`,
  `/usr/local/bin`, `/sbin`, `/usr/sbin`. An image config with no argv,
  or an argv naming no file, is refused by name
  (`OciImportNoEntrypoint`) — pass `--entry` to name the entrypoint the
  config does not.
- The entrypoint's **name** is the program's basename folded to the
  shim-name grammar (`[a-z0-9][a-z0-9_-]*`: lowercased, other characters
  folded to `-`). `argv[1..]` become `args_default`.
- `Env` and `WorkingDir` have no field in the payload model; they are
  recorded verbatim in `identity.annotations` as `oci.env` and
  `oci.working_dir`.
- The imported payload is an `app` payload whose entrypoint declares no
  `runtime_requirement` (a native/self-contained entrypoint): the
  container image's own interpreter and libraries are inside the slice.

### No extraction on import

The slice is one LimniFS image; files are never unpacked to the host.
The staging tree is transient and lives inside the importer. Mount,
inspect, and run the slice through the normal tfs paths:

```sh
tebako info hello.tfs --json
```

### Named refusals

| Name | Meaning |
|------|---------|
| `OciImportUnsupportedLayer` | a layer that is not tar or tar+gzip (zstd, nondistributable/foreign), an unreadable tar stream, or a device/FIFO entry |
| `OciImportUnsupportedConfig` | the config descriptor is not the OCI image config media type |
| `OciImportUnsafePath` | a layer entry carrying `..` or escaping the staging tree |
| `OciImportNoEntrypoint` | the image config names no argv, or its program is absent from the tree |
| `OciImportUnsupportedImage` | the layout carries no OCI image manifest (or a tebako artifact of a non-payload class) |
| `PyInstallerCookieMissing` / `PyInstallerArchiveMalformed` | not a PyInstaller one-file archive / its cookie or TOC disagree with the file |
| `AppImage*` | see the AppImage section below |

All are exit class 65 and write no output slice.

## Export a payload as an OCI artifact

```sh
# the payload as its §3 artifact in an OCI image layout
tebako oci export hello.tfs --layout ./out-layout

# …with the SBOM attached as an OCI v1.1 referrer
tebako oci export hello.tfs --layout ./out-layout --referrers

# …with the signature siblings (classical + PQC arm when the key has one)
tebako oci export hello.tfs --layout ./out-layout --referrers \
  --sign --key <keyid>

# verify the layout offline (digests, shapes, subject links)
tebako oci verify --layout ./out-layout
```

The payload artifact is the §3 shape: empty config, one layer whose
digest **is** the slice's sha256, annotations mirroring the embedded
manifest's identity. `--referrers` attaches the SBOM as a referrer
artifact whose subject is the payload manifest, tagged
`sha256-<payload manifest hex>.sbom.cdx.json`. The SBOM bytes are the
payload's embedded `/__tpkg__/sbom.cdx.json` when it carries one, else
the payload SBOM `tebako sbom <image>` generates.

Push the layout to a registry with the air-gap verbs (spec 38 §14):

```sh
tebako oci import --layout ./out-layout --to tfs+oci://registry.example/hello
```

## Round trip

```sh
# 1. a payload → an OCI layout with its SBOM referrer
tebako oci export hello.tfs --layout ./out-layout --referrers

# 2. the layout → a slice (byte-identical: the layer digest is the slice's sha256)
tebako oci import --image ./out-layout --out hello-back.tfs --json
#   {"lane":"payload-artifact","name":"hello","version":"1.2.3",
#    "sliceSha256":"sha256:…","treeHash":"sha256:…",
#    "entrypoint":{"name":"hello","path":"/bin/hello"}, …}

# 3. compare
sha256sum hello.tfs hello-back.tfs   # identical digests
```

The same lane closes through a registry:

```sh
tebako oci import --layout ./out-layout --to tfs+oci://registry.example/hello
tebako oci import --image tfs+oci://registry.example/hello:1.2.3 --out hello-back.tfs
```

A generic container image on a registry does not satisfy tebako's §3
artifact shape law and is refused `OciArtifactMalformed`: container
images travel as layouts, tebako artifacts as registry artifacts.

## PyInstaller one-file archives

```sh
tebako oci import --from-pyinstaller ./dist/hello --out hello-pyi.tfs --json
```

The archive must end with the 88-byte PyInstaller MEI cookie; the
archive's TOC is validated against the file, zlib-compressed members are
inflated in process, and the slice is built with:

- the original executable at `/bin/<name>` — the bootloader reads its own
  appended archive, so it is the entrypoint;
- every archive member decompressed under `/app/<member name>` (the
  interpreter-metadata types `n`, `o`, `d` are skipped with a note);
- the manifest's `args_default` is empty and the payload is an `app`
  payload with no runtime requirement.

Unsupported shapes are refused by name: a file without the MEI cookie
(`PyInstallerCookieMissing` — a one-dir bundle or another packager's
executable), or a cookie/TOC/inflation that disagrees with the file
(`PyInstallerArchiveMalformed`).

## AppImage — refused by name

```sh
tebako oci import --from-appimage ./hello.AppImage --out hello.tfs
# AppImageSquashfsUnsupported: … is an AppImage type 2 (SquashFS payload) …
```

Every AppImage shape is refused, with the reason:

| Shape | Refusal | Why |
|-------|---------|-----|
| type 2 (a SquashFS payload) | `AppImageSquashfsUnsupported` | tebako's SquashFS backend (`sqfs-sys` / squashfs-tools-ng) is an optional, POSIX-only, mount-only C library; no in-process Rust reader exists for extraction and no second SquashFS reader is written (spec 00 invariant 3) |
| type 1 (ISO 9660) | `AppImageType1Unsupported` | no ISO 9660 reader in the toolchain |
| not an ELF | `AppImageNotElf` | not an AppImage payload |
| any other type byte | `AppImageUnsupportedType` | not an AppImage shape |

Repack the AppImage's tree as an OCI image (tar+gzip layers) and use
`tebako oci import --image <layout>`; the OCI image importer applies the
layers with whiteouts, so an AppDir's tree survives the round trip.

## Caveats

- **Layer media types.** Only `application/vnd.oci.image.layer.v1.tar`
  and `…tar+gzip` are applied. zstd layers, nondistributable/foreign
  layers and Docker-schema manifests (`application/vnd.docker.distribution.
  manifest.v2+json`) are refused by name — convert with any OCI tool to
  the OCI image manifest with gzip layers.
- **Device nodes and FIFOs** have no tebako slice representation: a layer
  carrying one is refused (`OciImportUnsupportedLayer`).
- **Determinism.** The generated manifest's `created` follows the
  deterministic stamp (`SOURCE_DATE_EPOCH`), and the image is written
  with the press recipe's normalization, so re-importing the same layout
  with the same epoch produces a byte-identical slice.
- **Provenance referrers** ride the publish path (`tebako publish`, spec
  38 §13); the layout export carries the SBOM referrer and the signature
  siblings.
- **Registry pull lane** carries tebako payload artifacts
  (`tfs+oci://…`); a foreign container image is imported from a layout
  directory or archive.
- **Export source** is a payload `.tfs` slice (the payload image a
  pressed package carries as a slot): export a pressed package by naming
  its payload `.tfs`; the stitched package file itself is not a tfs
  image and is not a layout source.
