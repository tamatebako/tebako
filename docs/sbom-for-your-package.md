# SBOM for your package: sidecar + embedded

Every package `tebako press` builds can carry a **complete software bill
of materials** — one CycloneDX 1.6 document describing the artifact you
just built, composed from:

- the **payload closure** (the gems / wheels / binaries your app
  brought),
- the **runtime pair** you pressed against (interpreter exe + env
  image — their own published SBOMs),
- the **tebako build stack** (the bootstrap the package rides, the
  link-unit and the preload shims).

The document lands in two places — a **sidecar** beside the package for
your CI and scanners, and an **embedded copy inside the payload image**
for verification at the receiving end.

Normative reference: spec 15 §8c (`docs/spec/15-info-command.md`),
spec 03 (`identity.sbom.ref`), spec 53 §3/§5 (SPDX rendering, policy
gate).

## Press with `--sbom`

```sh
tebako press -r . -e mycli --sbom
```

Outputs:

| output | what it is |
|--------|------------|
| `mycli.cdx.json` | the composite SBOM sidecar beside the package |
| `mycli.cdx.json.sha256` | its trust anchor (`<hex>  <basename>`) |
| `/__tpkg__/sbom.cdx.json` (inside the payload image) | the same document, byte for byte |
| `identity.sbom.ref: /__tpkg__/sbom.cdx.json` | the manifest pointer to it |

`--no-sbom-embed` writes the sidecar only (the image stays free of the
embedded copy and the manifest declares no `identity.sbom.ref`).

### Supplying SBOMs explicitly

By default the press looks for the SBOMs a release publishes beside its
artifacts (`<runtime>.cdx.json`, `<runtime>.tfs.cdx.json`,
`<bootstrap>.cdx.json`) — and for the tebako stack, the release's stack
aggregate `tebako-<ver>-stack-<triplet>.cdx.json`, fetched sha-pinned
into the bootstrap store entry (`bootstraps/<ver>-<triplet>/`) with the
bootstrap itself (spec 15 §8c.6). When present, that one document is the
composite's stack source: every stack component is embedded inline in
your composite, no network needed to read it later.

Pass them yourself when your runtime or stack lives elsewhere (an
explicit `--sbom-stack` always wins over the default stack asset):

```sh
tebako press -r . -e mycli --sbom \
  --sbom-runtime ~/.tebako/runtimes/ruby-4.0.9-2.8.114-macos-arm64/tebako-runtime-2.8.114-ruby-4.0.9-macos-arm64.cdx.json \
  --sbom-runtime ~/.tebako/runtimes/ruby-4.0.9-2.8.114-macos-arm64/tebako-runtime-2.8.114-ruby-4.0.9-macos-arm64.tfs.cdx.json \
  --sbom-stack ./link-unit-2.8.114-macos-arm64.tar.gz.cdx.json
```

A supplied SBOM must describe the artifact it is merged for: its subject
digest must be the runtime exe's / env image's / bootstrap's sha256 on
disk. A mismatch is a named refusal (exit 70) — the merge never guesses.

When no SBOM is available for an artifact, the composite records a
**root-only** component for it (the artifact's own sha256,
`tebako:sbom:inventory-source=synthesized-root`) and an annotation
saying so — the absence is visible, never silent.

### Layers, owners, and who to call

Every component names its **layer** (`tebako:sbom:layer`) and the group
root names the layer's **owner** (`tebako:sbom:owner`, also the
CycloneDX `supplier.name`):

| layer | owner | what is in it |
|-------|-------|---------------|
| `payload` | `packager` (you) | your app's closure |
| `runtime` | the runtime factory (e.g. `tebako-runtime-ruby`) | interpreter exe + env image |
| `stack` | `tebako` | bootstrap, link-unit, preload shims |

A scanner finding is attributable to the layer and its owner — the end
user knows whether to call the app developer, the runtime factory or
tebako.

### Two placements: embedded and sidecar

- **Embedded** `/__tpkg__/sbom.cdx.json` — the payload's ingredient
  truth. Its subject is the payload with `hashes` = the payload's
  **tree hash** (the spec 03 §7 fixed point), and the manifest pins the
  document's bytes with `identity.sbom.sha256`. An SBOM never states a
  digest of the artifact that contains it: embedding does not change the
  subject's identity.
- **Sidecar** `<output>.cdx.json` beside the pressed artifact — the same
  components, but its subject is the **pressed artifact's file sha256**
  (the transport identity that cannot live inside), with a `bom`
  external reference pointing at `embedded:/__tpkg__/sbom.cdx.json` and
  that document's sha256 in `hashes`. This is the build-artifact output
  for registries, CI, CRA.

### Honest completeness

The composite carries a CycloneDX `compositions` entry: `aggregate` is
`complete` only when every source claimed completeness. CycloneDX names
the side the document *represents*: a missing or synthesized runtime or
stack SBOM means only the first party is represented
(`incomplete_first_party_only`), a degraded payload inventory means only
the third party is represented (`incomplete_third_party_only`); both
sides incomplete gives `incomplete`, and a source declaring no
completeness at all gives `unknown`. `tebako-verify policy --require-sbom-complete`
refuses anything but `complete`; `--require-sbom-layer runtime` refuses a
composition with no runtime layer.

### What the document looks like

- `metadata.component` is **your package**: name, version, purl, and a
  sha256 equal to the payload's **tree hash** (the merkle root that
  excludes `/__tpkg__/` — so embedding the SBOM never changes the digest
  it describes). `tebako:sbom:subject-digest` says which digest it is.
- every merged source becomes a **group root** component
  (`tebako:sbom:root=true`, `tebako:sbom:group=<role>`,
  `tebako:sbom:source=sha256:<source document digest>`), and its
  components carry the same group/source marks.
- `dependencies`: the package depends on every group root (payload
  image, runtime exe, runtime env image, bootstrap, link-unit, …), and
  each group root depends on its own components.
- `metadata.properties` records one `tebako:sbom:source` entry per
  merged document (`<role>:<label>:sha256:<digest>`) — the audit trail
  of exactly what was merged.
- determinism: with `SOURCE_DATE_EPOCH` pinned, two presses on unchanged
  inputs are byte-identical.

## The end-user view (no build tools)

```sh
tebako sbom ./mycli.tfs --summary
# mycli 1.2.3 — payload 42 (closure 26); runtime tebako-runtime-ruby 313 (exe 1, image 312); stack 2.8.114 148; total 503 — composition complete

tebako sbom ./mycli.tfs --layer runtime --out runtime.cdx.json
tebako sbom ./mycli.tfs --layer payload --format spdx --out payload.spdx.json
```

`--summary` prints one computed line per layer (counts derived from the
document, never hardcoded); `--layer payload|runtime|stack` emits only
that layer's components and edges (CycloneDX, or its SPDX 3.0.1 twin).

## Consumer × document

| Consumer | Reads | Why |
|----------|-------|-----|
| end user / operator | embedded composite (`tebako sbom ./mycli.tfs`, `--summary`) | what am I running, and who owns each finding |
| enterprise / government compliance (CRA, air-gap) | sidecar composite + signature (+ VEX, airgap bundle) | artifact-bound, signed, offline-verifiable |
| distributor | payload layer + sidecar composite as build artifact | their own supplier obligation; they never re-author runtime/stack |
| auditor of Tebako itself | `tebako-<ver>-stack-<triplet>.cdx.json` (or `tebako sbom --stack` offline) | what Tebako ships, once per release |
| runtime factory | its own `<runtime>.cdx.json` / `.tfs.cdx.json` | already published; becomes an input |

## The tebako stack SBOM (`tebako sbom --stack`)

"what is Tebako, version X, platform T?" is answered by ONE document per
shipped triplet, published with every tebako release:
`tebako-<ver>-stack-<triplet>.cdx.json` (+ `.sha256`, `.asc`/`.pqc.asc`,
SLSA provenance). Its subject is tebako version × triplet, its
components are the release's per-asset SBOMs merged through the same
composite grammar — bootstrap, link-unit/driver/tfs, preload shims, the
CLI and tools, the Rust crate graph (dwarfs-t-rs, rnp-src/botan-src, …).

Reproduce it offline from the release's per-asset SBOMs (the same bytes,
the same `SOURCE_DATE_EPOCH`):

```sh
SOURCE_DATE_EPOCH=<tag commit epoch> tebako sbom --stack \
  --version <ver> --triplet <triplet> \
  --out tebako-<ver>-stack-<triplet>.cdx.json \
  <asset>.cdx.json …
```

`--crate-inventory <crate-inventory.json>` takes the build-time capture
of any stack piece in place of its per-asset SBOM; `--format spdx`
renders the SPDX 3.0.1 twin; `--json` prints a machine-readable stack
report (with `--out`).

Normative reference: spec 15 §8c.6.

## Scanning

`osv-scanner --sbom=mycli.cdx.json` parses the composite like any
CycloneDX 1.6 document: you get the payload findings you had before plus
the runtime and tebako-stack components.

## Reading the embedded SBOM

```sh
tebako sbom mycli.tfs                 # prints the embedded composite verbatim
tebako sbom mycli.tfs --format spdx   # the SPDX 3.0.1 twin, same inventory
tebako sbom mycli.tfs --verify        # validate it against the image
```

`tebako sbom <image>` reads the embedded copy when the image carries
one. `--no-embedded` (or `--closure <path>`) regenerates the payload-only
document; an image without an embedded SBOM generates one as before.

### Verification (offline)

`tebako sbom <image> --verify` and `tebako-verify sbom` check:

- the manifest parses, `identity.sbom.ref` is the embed location, and
  the embedded document's sha256 is the manifest's `identity.sbom.sha256`;
- the SBOM subject's sha256 is the image's **recomputed** tree hash
  (never the manifest's word alone), and its name+version are the
  manifest's identity;
- every recorded source digest has a group root carrying it, with a
  digest of its own; every component names a recorded source;
- the subject's dependency edge names the group roots.

```sh
tebako-verify sbom mycli.cdx.json                              # the document alone
tebako-verify sbom mycli.cdx.json --manifest manifest.yaml --subject <tree-hash>
tebako sbom mycli.tfs --verify --sidecar mycli.cdx.json --artifact mycli   # embedded + sidecar
tebako-verify sbom embedded.cdx.json --sidecar mycli.cdx.json --artifact mycli
```

The sidecar checks: its subject sha256 is the artifact file's sha256,
the sidecar references `embedded:/__tpkg__/sbom.cdx.json` by the embedded
document's actual sha256, the subject identity and the component set are
the embedded document's.

A tampered or missing SBOM fails by name (evidence class 83, manifest
class 65) — never silently accepted.

## Policy gate and publishing

- `tebako-verify policy <compliance-bundle> --require-sbom` denies a
  bundle that carries no verified SBOM evidence;
  `--require-sbom-complete` refuses an incomplete/unknown composition and
  `--require-sbom-layer runtime` refuses a composition without that layer.
- `tebako compliance bundle --payload <image>` carries the composite
  sidecar as `sbom.cdx.json` when the image has an embedded composite
  (`--sbom-payload-only` keeps the payload-only SBOM).
- `tebako publish` publishes the composite the press embedded as
  `<artifact>.sbom.cdx.json` (the same asset name as before; the
  component set is extended). `--sbom-payload-only` publishes the
  payload-only document instead.
