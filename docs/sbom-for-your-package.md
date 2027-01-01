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
`<bootstrap>.cdx.json`). Pass them yourself when your runtime or stack
lives elsewhere:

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

- the manifest parses and `identity.sbom.ref` is the embed location;
- the SBOM subject's sha256 is the image's **recomputed** tree hash
  (never the manifest's word alone), and its name+version are the
  manifest's identity;
- every recorded source digest has a group root carrying it, with a
  digest of its own; every component names a recorded source;
- the subject's dependency edge names the group roots.

```sh
tebako-verify sbom mycli.cdx.json                              # the document alone
tebako-verify sbom mycli.cdx.json --manifest manifest.yaml --subject <tree-hash>
```

A tampered or missing SBOM fails by name (evidence class 83, manifest
class 65) — never silently accepted.

## Policy gate and publishing

- `tebako-verify policy <compliance-bundle> --require-sbom` denies a
  bundle that carries no verified SBOM evidence.
- `tebako publish` publishes the composite the press embedded as
  `<artifact>.sbom.cdx.json` (the same asset name as before; the
  component set is extended). `--sbom-payload-only` publishes the
  payload-only document instead.
