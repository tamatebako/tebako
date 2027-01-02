# Spec 13 — Factories and releases

Normative specification of the production pipeline: how sources, runtimes,
and the product are built and published. Each repo builds its own
platforms and publishes its own releases — tebako-owned C/C++ is built
only in `dwarfs-t` (upstream ruby's own C builds in the two ruby
factories, as vendored upstream source).

## 1. The chain

```
upstream language release (ruby-lang.org)
   │  cron monitor (tamatebako/ruby) detects → onboards or files drift issue
   ▼
SOURCE FACTORY: tamatebako/ruby
   canonical patches + versions.yml → lint matrix → release:
   tfs-ruby-<ver>-src[-<scenario>].tar.gz + per-tarball .sha256 sidecars
   (e.g. v0.2.8: 149 assets; no aggregate SHA256SUMS — tebako#1323)
   │  workflow_run success → repository_dispatch (TEBAKO_CI_PAT_TOKEN)
   ▼
RUNTIME FACTORY: tebako-runtime-ruby
   pin-bump PR (DEFAULT_RELEASE) → matrix build per (version × triplet) →
   release: tebako-runtime-<ver>-<lang>-<lv>-<triplet>[.exe] + .tfs (image era;
            grammar + era law in spec 05 §2)
            + per-asset <asset>.sha256 sidecars + per-package
              <stem>.manifest.json shards (the sidecar-era authority,
              spec 05 §2)
            + per-artifact .asc on signing-enabled lines (spec 09 §5)
            (no monolith release assets — manifest.json / SHA256SUMS
              are derived consumer-side, spec 13 §2a)
   │  consumed by
   ▼
PRODUCT: tebako-rs
   press resolves runtimes from the index; bootstrap resolves at run time.
dwarfs-t (C++ format lib) → releases → dwarfs-rs (FFI crate) → tebako-rs
```

## 2. Source factory rules

- Patches are canonical unified diffs; naming carries semantics:
  `tfs-ruby-<major>-<minor>-x-<slug>.patch` (whole line) vs
  `...-<patch>-<slug>.patch` (exact release; supersedes the `-x-` form for
  that version only).
- `versions.yml`: per version — official URL + sha256 + line. Every fetch
  is sha256-verified.
- `tools/apply <version> --platform <scenario>` produces scenario trees
  (`linux-gnu`, `linux-musl`, `msys-pass1`, `msys-pass2`); the unsuffixed
  asset is byte-identical to the linux-gnu scenario (back-compat).
- Any patch that fails `git apply --check` aborts the build — loud, never
  silent.

## 2a. The release-index entry (manifest.json, locked)

One entry per runtime PACKAGE (the executable), additive forever.
**Publish shape (tebako#493, locked 2026-08-30; the finalize pass
DELETED 2026-09-12, roadmap 85):** each platform's publish invocation
writes ONLY its own payload assets plus the write-once metadata that
describes them — the per-asset `<asset>.sha256` sidecar (coreutils
`<sha>  <file>`, hashed from the local bytes) and the per-package
`<stem>.manifest.json` shard (the entry below, served standalone, every
sha field re-anchored to the served bytes; on signing-enabled lines the
shard also declares each artifact's `signature` block — the `.asc`
spellings are the factory's to declare, written at publish) — and, on
signing-enabled lines, signs them IN THE SAME INVOCATION (spec 09 §5):
every payload asset's `<asset>.asc`, every shard's
`<stem>.manifest.json.asc`, every sidecar's `<asset>.sha256.asc`. A
signature a shard declares but the invocation does not produce fails
the leg, never ships.

**No shared mutable name exists.** The monoliths (`manifest.json`,
`SHA256SUMS.txt`) are NEVER release assets: they are derivable
conveniences computed consumer-side from the asset listing plus the
shards (`tebako-pkg release-index`), for humans and audit only. A
MISSING monolith is therefore the normal state of a live release, and a
STALE one cannot exist — nothing on the release has a second writer.
Release notes are written once at release creation and never rewritten.
This kills the rendezvous: the 2026-08-29 wedge (four platform jobs
racing two shared monoliths) and the 2026-09-12 wedge (the finalize
pass burning the full metadata budget on GitHub's deleted-asset-name
422 — the delete-then-re-upload convergence loop sustaining the very
reservation it waited out) are the same physics: aggregation forces
mutation, mutation forces delete-then-replace, replace is the wedge.

**The immutability rule (locked 2026-09-12).** Every release asset name
is write-once. A bad asset is never deleted-and-replaced: the registry
entry gets `status: withdrawn` (spec 04 §2 — resolvers refuse it by
name) and the fix ships as the next patch line. Completeness is a
QUERY, not a gate: the expected matrix ⊆ the listed names, each with
sidecar + shard + `.asc` (the audit mode computes it read-only), and
the publication event is the in-repo `tpkg-registry.yaml` commit — git
arbitrates concurrency, never release-asset mutation.

**A line's second release rides the serial tag (§4a, tebako#1248).**
The wrapper factories' `v<line>-<N>` publish carries the SAME asset
names under a NEW tag — write-once is per release object, so no served
name ever re-fires — and the composed fetch path
`{base}/<tag>/<asset>` carries the serial in the tag segment only; the
asset stems stay line-spelled, and every shard's `tebako_version` stays
the line.

Payload assets stay byte-immutable; the per-leg metadata is write-once
by construction (identical content on a re-run is a digest-match skip —
a re-run never replaces). Sidecars and shards are the authority; the
resolver reads them first (spec 05 §2).

**Bundle-era publish shape (additive, 2026-09-24 — spec 36 owns the
format).** A bundle-era line publishes THREE assets per leg —
`<stem>.tar.gz` (the bundle: exe + env image + member pins),
`<stem>.tar.gz.sha256`, `<stem>.manifest.json` — plus one `.asc` of
each on signing-enabled lines (spec 09 §5's every-served-name rule
intact). The shard gains the additive `bundle` block (spec 36 §3) and
keeps its per-member pins. The asset budget this buys: a signed catalog
publish drops from ~1,800 assets (over GitHub's 1,000-asset release
ceiling — the v0.16.28 wedge) to ~805, and a routine tips release to
~175. Release topology follows spec 36 §6: tips by default, catalog
runs are for migrations and derive their own per-platform shard tags,
withdrawal bounds growth.

```json
{
  "tebako_version": "0.17.0",
  "contract_version": 2,
  "ruby_version": "4.0.7",
  "platform": "macos-arm64",
  "filename": "tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64",
  "sha256": "…", "size_bytes": 38683544,
  "abi": "arm64-darwin-23",
  "capabilities": ["zjit", "free_threaded"],
  "signature": {"keyid": "efc3c250f7862a48",
                "asc": "tebako-runtime-0.17.0-ruby-4.0.7-macos-arm64.asc"},
  "image": {"filename": "….tfs", "sha256": "…", "size_bytes": 7658081,
            "signature": {"keyid": "efc3c250f7862a48", "asc": "….tfs.asc"}}
}
```

- `abi` is the runtime's own platform string (ruby:
  `Gem::Platform.local.to_s` — `RbConfig::CONFIG["arch"]` with the darwin
  segment hyphenated). Native-extension payloads constrain BOTH the
  version line and this line (spec 05 §5); readers that predate the key
  ignore it (the compat window — an absent `abi` never fails a check).
- `capabilities` (additive, tebako#1347; schema
  `docs/spec/schemas/runtime-manifest.yaml` MINOR 4): the runtime line's
  declared build features for THIS platform entry — an array of strings
  from the fixed vocabulary

  ```
  zjit | yjit | jit | free_threaded | musl | sdk | windows_signed
  ```

  One vocabulary, one owner: the runtime factory declares it; the loader
  (spec 17 §2.2a), the product query surfaces and the published coverage
  matrix read it — a new runtime line or flavor needs manifest data, not
  a product-code special case. Rules:

  - The loader's default JIT policy derives from the declaration
    (spec 17 §2.2a): `zjit` → ZJIT, else `yjit` → YJIT, `jit` alone or
    no JIT capability → no default; a JIT the runtime did not declare is
    never picked.
  - Absent = a legacy manifest (every pre-#1347 release): the loader
    keeps the version-based JIT heuristic, byte-for-byte.
  - Unknown strings (future vocabulary) are ignored with a named
    diagnostic — never a hard failure, never a guess. A present but torn
    value (not an array, or a non-string member) declares nothing and
    raises the same named diagnostic.
  - **Public capability matrix.** The runtime coverage page renders
    JIT / free-threaded / musl / SDK / Windows-signing per published
    line × platform from the published release cards — no hand-maintained
    table (the site generation lives outside this repo, tebako.org). The
    product-side offline mirror is `tebako runtime capabilities <engine>
    [--json]`; the `--json` document is `runtime_capabilities_schema: 1`
    (`runtimes[]` rows: `engine`, `lang_version`, `tebako_version`,
    `platform`, `capabilities_declared`, `capabilities`,
    `ignored_capabilities`, `diagnostics`, `jit_policy`,
    `jit_policy_source`, `jit_env`).
  - Factory emission of `capabilities` is a follow-up; the product
    accepts both legacy manifests and capability-declaring ones today.
- `precompiled` (additive, tebako#1439; schema
  `docs/spec/schemas/runtime-manifest.yaml` MINOR 6): the env image's
  precompiled interpreter state — the engine-specific boot artifacts the
  image carries, declared per engine kind (`python-pyc` | `java-cds` |
  `node-v8cache` | `ruby-index` | `dotnet-r2r`) with the archive's
  in-image `path`, `sha256`, optional `size_bytes` and the interpreter
  `flag` the runtime's default composes from it, plus `reproducible:
  true` and an optional pinned `source_date_epoch`. Absent = not
  precompiled (the additive rule; the interpreter boots cold). The block
  is a DEFAULT, never a lock: the loader adds no layer and no gate reads
  it; a payload that overrides interpreter flags still runs, and a
  stale/mismatched archive is ignored by name (spec 17 §2.2b). The
  factory owns both the archive and the declaration — the per-engine
  recipes are the contract in `docs/precompiled-interpreter-state.md`.
  A torn or non-deterministic block is refused by name at read: unlike
  a torn `capabilities` value it declares nothing and never silently
  downgrades. Emission is the factory follow-up; the product reads
  legacy and precompiled cards today. (Spec 17 §2.2b owns the semantics
  and the query surfaces.)
- The image nests under `image` (name + sha + size); the exe's own
  digest is the entry's `sha256`. `contract_version` negotiates the
  launcher semantics (spec 17).
- **`image_lean` (additive, tebako#1440; schema
  `docs/spec/schemas/runtime-manifest.yaml`):** the lean env image of the
  same runtime identity — the same shape as `image` (`filename`,
  `sha256`, optional `size_bytes` / `signature`), beside the full
  `image` facet on the SAME row. The identity triple (`tebako_version` +
  `{engine}_version` + `platform`) is unchanged: the profile is a
  fourth, additive axis, never a second row grammar and never a new
  platform spelling. The factory's asset name is its own to declare
  (flowed verbatim like `image.filename`; the conventional spelling is
  `tebako-runtime-<ver>-<engine>-<lv>-<triplet>-lean.tfs`). Absent = the
  line publishes no lean env image.
  - The lean image is a DISTINCT artifact: same interpreter exe, a
    smaller env image (no docs / ri / test trees; unused default gems
    dropped; precompiled bytecode on the A2 line). A payload that pins
    `runtime_profile: lean` (spec 03 §2.11) resolves ONLY a lean row
    (spec 05 §5) — the store keeps it at
    `runtimes/<lang>-<lv>-<ver>-<triplet>-lean/` (spec 05 §3). The full
    env image is never mutated or replaced to produce it.
  - **Factory follow-up (PLANNED, not shipped here):** publishing the
    lean env image asset + its `image_lean` facet, and the product's
    lean-row fetch path. The product side today reads the facet and
    resolves cached lean rows; a lean-pinned payload with no cached lean
    row is the named refusal (exit 69), never a fallback to `full`.
- `signature` (additive, opt-in per artifact — spec 09 §5): the exe
  carries the entry-level `signature`, the env image `image.signature`,
  a windows `dll` its own — each `{keyid, asc}` mirroring the registry
  model (spec 04 §2): `keyid` the signer's 16-lowercase-hex PRIMARY
  keyid (spec 09 §9's primary-vs-subkey rule), `asc` the detached
  sidecar's exact asset name within the same release (declared by the
  factory, flowed verbatim — consumers never synthesize it, exactly like
  `filename`). Absent marks a pre-signing release line — keep-forever
  (§8), installable under spec 09 §4's unsigned-fetch rule. Present ⇒
  the named `.asc` exists in the same release: a declaration without its
  signature asset is an invalid signing state (spec 09 §4 — exit 71 at
  fetch, and the publish fails before that, above).

## 3. Drift loop (SHIPPED pending PR merge: ruby#41, runtime-ruby#17)

- Monitor (daily cron): diff upstream releases vs versions.yml → new
  versions onboard (versions.yml entry + patch selection + lint) → PR →
  tag → release-src → dispatch. Failing patches → named issue carrying
  the failing hunk output.
- Publish → pin bump: `runtime-pin-bump.yml` (on release-src success)
  dispatches `bump-source-pin.yml` in the runtime repo → branch
  `bot/source-pin-<tag>` → PR (no auto-merge; the matrix runs on the PR).
- Idempotent: re-runs with nothing new do nothing; no force-pushes.

## 4. Runtime factory rules

- Builds consume ONLY the source factory's releases (sha256-verified).
- Runtime entry driver: modern `tebako_fs_*` API only (nm gate: no legacy
  symbols); mounts each payload slot via multi-mount; the image-era
  driver prefers `TEBAKO_RUNTIME_IMAGE` (spec 06 §2).
- Image-era releases dual-publish interpreter + `.tfs` (back-compat);
  `.tfs` is a dwarfs-t-native (FlatBuffers metadata) image — upstream
  dwarfs cannot read it, so it carries OUR extension; `.dwarfs` is
  reserved for upstream-compatible images.
- Boot-smoke class (roadmap 19) runs per built runtime before publish:
  boot, stat family (statx regression), IO, bundler, locks.

## 4a. The wrapper-factory release tag — the line and its serial (tebako#1248, locked 2026-12-14)

The spec-29 wrapper-exe runtime factories (openjdk, truffleruby, jruby,
node, bun, …) publish on a pushed tag; this section owns that tag's
grammar and the publish flow around it. It retcons neither neighbor:
tebako-runtime-ruby versions releases off `VERSION` (a second release
there is a VERSION bump, never a suffix), and the toolkit feedstocks
keep §9's `<upstream-version>[-<packaging-revision>]`.

**The grammar (one owner — this section; the executable oracle is
`tpkg::versions::parse_release_tag`, and the factories' guards assert
parity with it).** A wrapper-factory release tag is

```
v<line>         — the line's FIRST release
v<line>-<N>     — a later release on the same line: <N> ASCII digits,
                  integer >= 2 (the first release carries no suffix,
                  so "-1" is never minted)
```

`<line>` is the factory's tebako tools line — dotted decimals, at least
two components, dash-free (spec 05 §2: a tebako line never carries `-`,
so the dash is the unambiguous serial separator). A second release on
the same line mints `v<line>-<max+1>` over the line's existing tags —
never a reuse, never a move (§8's keep-forever stands: every published
tag and its release object stay). Every other shape — `v2.8.103-1`,
`v2.8.103-a`, `v2.8.103-2-1`, a tag off the recipe's line — is refused
by the factory's publish guard, the refusal naming the tag and the rule
it broke.

**The flavor mapping.** A factory whose flavors share one distribution
identity and one language version (truffleruby's native + jvm MODES —
spec 28 §8's mode-rides-the-line rule) has ONE releasable line PER
flavor. A tag publishes exactly the flavor whose `wrapper_tebako`
equals the tag's LINE — **the serial is ignored for the mapping**
(`v2.8.103-2` maps exactly where `v2.8.103` maps). The mapping's two
refusals are unchanged and load-bearing: a tag whose line matches MORE
THAN ONE flavor's line is refused (two flavors on one line is the
broken mode-line mapping — the truffleruby tag run 49204105871 died on
exactly it, and the store/asset collision below is why it must die);
a tag whose line matches NO flavor's line is refused. Never a guessed
flavor. Flavors that differ in distribution identity or language
version (openjdk's temurin/graalvm — different implementations,
different `<lang>-<lv>` store ids and asset stems) collide on nothing
and MAY publish side by side onto one tag; the one-line-per-flavor
rule binds exactly the flavors that WOULD collide.

**Where the serial surfaces — and where it never does (MECE, each with
its reason):**

| Surface | Serial? | Why |
|---|---|---|
| The tag name | YES | a second publish event on one line needs its own tag; tags are write-once |
| The release object | YES | releases are per-tag; the suffixed tag names its own release object, and the plain tag's release stays keep-forever |
| The composed fetch path `{base}/<tag>/<asset>` (spec 04 §3, spec 05 §2) | the TAG segment carries it; the ASSET segment NEVER | the asset stems (`tebako-runtime-<ver>-…`) key on the line and are dash-free there — a serial in the stem would fork the store identity and break every line-keyed name |
| The registry row | `release.ref` (the version-level ref or the per-row MINOR-6 one) carries the FULL tag; every identity field — `version`, the shard's `tebako_version`, any `runtime_requirement` — carries the LINE only | the ref names the SERVING release (spec 04 §2); the identity is the line. Rows move to the newest serial exactly like spec 38 §3's serial rule; the plain tag's release keeps serving the line's first publish |
| The recipe pin (`runtime.wrapper_tebako`, per-flavor `flavors.<f>.wrapper_tebako`; `tools.release` where a recipe carries no wrapper pin) | NEVER | the pin IS the line; the serial is computed at tag time, never authored |
| The store id `runtimes/<lang>-<lv>-<ver>-<triplet>/` (spec 05 §3) | NEVER | the entry is line-keyed: **two releases on one line do NOT coexist in a store** — one identity, and a cached entry installed from any serial of the line satisfies line-level resolution (verification stays at fetch/install, never per run). A consumer that needs the newer serial's bytes pins the full tag (the factories' `owner_smoke.release` already flows it verbatim) or the newer row's digest. Two FLAVORS on one line collide here AND in the release's asset namespace — the mapping refusal protects exactly that |
| The artifact bytes and the shard's identity triple | NEVER | the serial is publish mechanics, not content identity |

**Line-derived flows keep resolving the plain tag (locked).** Every flow
that derives `{base}/v<line>/…` from the line ALONE — the bootstrap's
registry-less fallback probes, an authored `runtimes:` config pin or
`TEBAKO_RUNTIME_MIRROR` naming the factory base (spec 05 §2's chain
steps 1/2/4) — resolves the line's FIRST release, immutable forever;
only registry-mediated flows (spec 05 §2's step 3, `release.ref` flowed
verbatim) ever see a serial. A monitor re-release therefore never
silently swaps the bytes a line-pinned consumer resolves, and the
serial never enters a constraint, a `;tebako=` preference, or a store
path — resolution vocabulary stays line-keyed.

**The full-tag pin discipline (press / compose / authored pins).** Any
consumer that needs a line's LATER release — a feedstock's
`owner_smoke.release`, a compose lock's `source:` root, or any authored
release reference — pins the FULL tag (`v<line>-<N>`), never the line:
a line-only pin resolves the plain tag's FIRST release by construction
above. Press and compose flow a registry row's `release.ref` (the full
serving tag) verbatim into the lock's download root (spec 23 §13.6)
and never re-derive the tag from the line; a direct reference names
the full tag in its version position.

**Tag-on-merge (the flow this grammar unblocks).** A release-monitor
bump that merges on an unchanged tools line previously published
nothing until a hand tag (jruby#64's 17.5 h gap, node#55, and the
rolled lines between `v2.8.60` and `v2.8.103` that never shipped). On
a monitor-merge to main the factory's tag-on-merge workflow mints
`v<line>` when the line has no release tag yet, else
`v<line>-<max+1>` over the line's existing tags, and the tag push fires
the tag-gated publish — no hand step (the tebako-packages/metanorma
tag-on-merge shape, adapted to read the line from the Tebakofile). A
pull-request run of the workflow dry-run-prints the would-be tag and
pushes nothing.

**The pin-roll bot is flavor-aware.** For a single-flavor factory the
tools-pin roll is unchanged: it moves the line, and a monitor bump on
the unchanged line publishes through the serial. For a factory with
several same-identity flavors (the truffleruby shape above) the roll
leaves every flavor on its OWN line — it moves the flavor(s) meant to
publish, or each flavor to its own line, and NEVER lands two flavors
on one line: that state is unpublishable by construction of the
mapping refusal (the v2.8.103 roll put both truffleruby flavors on
one line, and the tag run refused it).

**The guard.** The factory's publish guard accepts the grammar above,
validates the serial's arithmetic (digits, `>= 2`), maps the tag's line
to the flavor with the suffix ignored, and keeps both mapping refusals;
every refusal names the tag and the broken rule. Pre-change consumers
fetch a serial tag unmodified — `release.ref` was always flowed
verbatim; the one consumer-side derivation that read the tag as the
line (the shim's registry-row fallback for a row with no artifact
witness) is serial-aware from this change on, and rows carrying
per-triplet artifact witnesses derive the line from the stem on every
reader, old or new.

## 5. Product release pipeline (tebako-rs; roadmap 01/02)

- Tag → prepare → per-platform NATIVE builds (macOS arm64/x86_64,
  linux-gnu x86_64/arm64, linux-musl x86_64/arm64 via cargo-zigbuild,
  windows ucrt64) plus the `wasi-wasm32` leg — the portable bootstrap
  module (`tebako-bootstrap-<ver>-wasi-wasm32`, a `wasm32-wasip1`
  artifact, spec 17 §1a, tebako#1466) → size-gate table (bootstrap
  < 3 MB, hard fail) →
  per-asset `<asset>.sha256` sidecars + completeness guard (expected
  asset set, every object sidecarred, no aggregate monolith; a partial
  upload fails the release) → signed (spec 09) once ceremony lands. The
  release index IS the published asset set plus each asset's write-once
  sidecar: `SHA256SUMS` and `manifest.json` are never product release
  assets (tebako#1323).
- Every shipping leg closes with a GitHub artifact attestation
  (`actions/attest-build-provenance`, SLSA Build L3) over the exact
  staged bytes its publish job uploads — sign-then-hash means the
  attested digest is the signed artifact's. `finalize` attests the
  per-asset sidecar set.
  The arm rides the same `upload_url` gate as the uploads, so PR
  rehearsals never attest. Consumers verify with
  `gh attestation verify <asset> --repo tamatebako/tebako`.
- **The build/publish split (additive, 2026-10-07, tebako#649 — the
  factory's tebako-runtime-ruby#190 pattern):** a shipping leg never
  touches the release. It stages, signs (when its plane is armed),
  ship-gates, then hands the gated bytes to a runner-native publish job
  as an immutable in-run artifact whose `.leg-complete` marker is written
  only after every gate passed. The publish job is pure API work —
  download the artifact, guard the marker (a leg that failed ships no
  artifact and the publish job fails NAMED at the guard, never a silent
  skip), upload via `lib/release-upload.sh`. GitHub's re-run granularity
  is the job, so a publish-layer failure re-runs as a minutes-long
  download + upload of the immutable in-run artifact — never a rebuild.
  The installer legs feed from the platform legs' artifacts on every
  event (the rehearsal feed is the only feed), and `finalize` needs the
  publish jobs, not the legs.
- Reference shape: parsanol-rs release-binary.yml (native runners,
  dtolnay toolchain, upload-release-asset) + our additions (musl
  zigbuild, size gate, completeness gate).
- Resolution consumes the published asset listing + the per-asset
  `<asset>.sha256` sidecars (the BootstrapResolver's sidecar-first path).
  Readers of the retired product monoliths remain compatible with
  pre-tebako#1323 releases only; new releases publish neither file.
- rnp-rs consumed from crates.io with `vendored` — zero system librnp
  provisioning anywhere.

## 5a. The product release's SBOMs (tebako#1120, tracker tebako#1124)

**Status block.** SHIPPED: every non-installer released part carries a
sibling CycloneDX 1.6 document from the release pipeline on. SPDX is
DEFERRED until a consumer asks with evidence (the arc's standing rule).
The emitter is `sbom-cargo` (workspace bin crate, the `tebako-sbom`
model crate's second consumer after the spec 15 §8 verb) — one
CycloneDX document shape has exactly one owner.

- **Coverage and naming**: one `.cdx.json` per NON-INSTALLER released
  part (the six tools × seven platforms, the windows-arm64 trio, the
  POSIX preload shims, the eight link-unit tarballs, and the
  `wasi-wasm32` bootstrap module), named
  `<asset-stem>.cdx.json` — the asset's name minus its
  `.exe`/`.dylib`/`.so`/`.tar.gz` suffix (the feedstock template's
  spelling, e.g. `tebako-<ver>-macos-arm64.cdx.json`). Installer
  containers (MSI/pkg) carry NO SBOM: their content is the legs' signed
  tools, already SBOM'd per leg, and the container's own integrity
  rides its per-asset `.sha256` sidecar + `.asc` exactly as before
  (documented exclusion, not a gap).
- **The content model — the build's real inputs, captured at build
  time**: each leg generates its parts' SBOMs at stage time, from
  `cargo metadata --format-version 1 --filter-platform <rust target>`
  (the target-filtered resolve set — windows-only crates never appear
  in a linux SBOM — plus each crate's license string) joined with the
  build's own `Cargo.lock` (the per-crate checksums; the workspace
  lockfile floats by design, so the checksum evidence is captured in
  CI at build time, never checked in). Components: `pkg:cargo/<name>@
  <version>` purls, the lock checksum in `hashes` when registry-sourced
  (workspace/path/git crates name their source in a
  `tebako:crate:source` property instead), the license as a CycloneDX
  `licenses` expression. The dependency edges are the resolve graph's
  real edges (not the verb's flat form — cargo knows the graph).
  `metadata.component` is the asset itself (type `application` for
  exes, `library` for the preload shims, `file` for the link-unit
  tarballs) with the staged bytes' sha256 in `hashes` — computed at the
  same post-signing point as the sha256 fragments, so sign-then-hash
  keeps the SBOM's digest on the shipped bytes — and external
  references to the sibling `.asc` and the asset's own `.sha256` sidecar
  (spec 09 §2's anchors — the SBOM DESCRIBES, never anchors trust).
- **The determinism law** (spec 15 §8's, unchanged): components sort by
  purl; the serial derives from the document's identity content; the
  timestamp pins to `SOURCE_DATE_EPOCH`, which the prepare job exports
  as the tag commit's epoch (`prepare.outputs.sbom_epoch`) so a
  re-run of the pipeline on unchanged inputs reproduces byte-identical
  SBOMs.
- **The sidecars (tebako#1323)**: each `.cdx.json` is a published
  asset like every other one and carries its own `<sbom>.sha256` sidecar
  (finalize emits `out/sidecars/<sbom>.sha256` from the leg's
  `<stem>.cdx.sha256` fragment) plus its own signature arms (`.asc`,
  and `.pqc.asc` on a PQC-armed line). No aggregate row file exists to
  carry an SBOM digest. `lib/release-counts.sh` counts the SBOM set into
  `release_expected_parts` and its sidecars into the sidecar total — the
  single owner of the arithmetic. The same rule covers the eight
  link-unit tarballs: each ships its own `<asset>.sha256` sidecar
  (written from the leg's link-unit sha fragment).
- **Ship-gate discipline**: `.cdx.json` files ride the staged `out/`
  tree through the same upload path as every asset; `ship-gate.sh`
  needs no change — its operands are the explicit staged-name globs
  (`out/*-"$VERSION-$PLATFORM"`, `out/*.exe`, the preload library
  name), and a `.cdx.json` name matches none of them on any leg, so
  the smoke/audit arms never see a document (a JSON file has no bare
  launch and no dynamic closure to audit anyway).
- **The link-unit legs carry the build-time crate capture INSIDE the
  tarball** (spec 15 §8a, tebako#1121): before the tar, each link-unit
  leg runs `sbom-cargo --inventory-only` against the leg's own
  `cargo metadata --filter-platform <target>` + `Cargo.lock` (the same
  inputs the leg's `.cdx.json` consumes — one resolution, two
  serializations) and stages the result as `crate-inventory.json`
  beside the staticlibs. One tarball hash then covers the staticlibs
  AND the inventory their build resolved, so a runtime factory's exe
  SBOM (`tebako sbom --runtime-exe --crates …`) can never silently
  drift from the build's real crate set — on the pin-hit lane (the
  capture ships in the tarball) and the source-build lane (the factory
  runs the generator itself) alike. The capture grammar
  (`capture_schema: 1`) is owned by the `tebako-sbom` model crate's
  `capture` module; the consumer gates fail-closed on the schema
  version and tolerate additive members.
- **The stack SBOM per shipped triplet (spec 15 §8c.6, tebako#1476)**:
  one aggregate CycloneDX 1.6 document per shipped platform id —
  `tebako-<ver>-stack-<triplet>.cdx.json` for the eight shipped triplets
  (`macos-arm64`, `macos-x86_64`, `linux-gnu-x86_64`, `linux-gnu-arm64`,
  `linux-musl-x86_64`, `linux-musl-arm64`, `windows-ucrt64`,
  `windows-ucrt-arm64`; the list owner is `lib/release-counts.sh`'s
  `release_stack_platforms`). It is composed in `release.yml`'s finalize
  job by `lib/stack-sbom.sh` from the release's OWN published per-asset
  SBOMs: for each triplet the leg's `frag-<platform>/*.cdx.sha256`
  fragments name the input set (`lib/sbom-names.sh`'s
  `sbom_asset_of_stem` — the windows-arm64 leg's link unit is spelled
  `aarch64-windows-gnu`), every input is downloaded from the release and
  checked against the sign-then-hash fragment (a drifted input fails
  named), and the pinned CLI (the `lib/compliance-cli.sh` resolution,
  probed to serve `sbom --stack`) runs `tebako sbom --stack --version
  <ver> --triplet <platform>` with `SOURCE_DATE_EPOCH` = the tag
  commit's epoch. The asset name spelling has one owner
  (`release_stack_asset`); its subject is tebako version × triplet and
  its subject digest is the content-derived stack digest (spec 15
  §8c.6). It carries its own `<asset>.sha256` sidecar (written to
  `out/sidecars/` like every other asset), its `.asc` / `.pqc.asc` arms
  through the same `lib/sign-release.sh` pass (uploaded before the
  signing pass, after the compliance bundle so the compliance
  release-asset lane — which describes assets, not the stack aggregate —
  never sees it), and an SLSA L3 provenance attestation from finalize
  (`out/tebako-*-stack-*.cdx.json`). `release_expected_parts` counts the
  stack SBOMs (8) with the rest of the release's objects; the
  completeness gate and `release-guard.sh` cover them like every other
  asset. The CLI caches the asset beside the bootstrap
  (`bootstraps/<ver>-<triplet>/`, spec 19 §4) as the default
  `--sbom-stack` source for `tebako press --sbom` (spec 15 §8c.6).

## 5b. The release compliance bundle (tebako#1390)

**Status: SHIPPED.** Every product release carries one compliance bundle
(spec 45 §10) — the CRA/VEX evidence artifact produced automatically by
`release.yml`'s `finalize` job, never a manual step:

- **The asset**: `tebako-compliance-<version>.tar.gz` — the deterministic
  archive built by `lib/compliance-bundle.sh` from the release's published
  `.cdx.json` SBOMs and the per-asset sidecars finalize wrote — plus its
  write-once `<asset>.sha256` sidecar and, on a signing-armed line, its
  `.asc` / `.pqc.asc` arms and the sidecar's, made by the same
  `lib/sign-release.sh` pass as every other object (spec 09 §5). The
  naming owner is `lib/release-counts.sh` (`release_compliance_asset` /
  `release_compliance_stem`); `release_expected_parts` counts the bundle
  as one part, so its sidecar and arms ride the same totals.
- **Coverage**: every non-installer released part (the tools, the
  preload shims, the link-unit tarballs) is a `release-asset` subject
  whose identity is its published SBOM's `metadata.component`, anchored
  to its release sidecar. Installer containers stay outside (they carry
  no SBOM — §5a's documented exclusion).
- **The verify gate**: `lib/compliance-verify.sh` runs after the upload
  and signing pass and before the completeness gate — it requires the
  asset and its sidecar in the release listing BY NAME, downloads the
  SERVED archive and sidecar back, checks the served bytes against the
  sidecar finalize staged, and runs `tebako compliance verify` on the
  served archive strictly offline with the pinned CLI
  (`lib/compliance-cli.sh`: the previous complete release's `tebako`
  asset sha256-verified against its sidecar, bootstrapping loudly on the
  release's own pinned CLI while no published CLI serves the
  `--release-assets` lane yet). A missing, drifted or tampered bundle
  fails the gate by name.
- **The audit**: `lib/release-guard.sh` refuses a release with no
  compliance bundle asset by name; the completeness count includes it;
  no monolith is introduced (the bundle is one content asset with its own
  sidecar, not a release-wide index — tebako#1323 intact).

The factory/feedstock wiring recipe is spec 45 §11.

## 6. Matrix and tier policy (locked)

- Exhaustiveness lives where it's cheap: source factory lints ALL
  versions per push; runtime factory builds ALL (version × triplet) on
  release/weekly; consumers test LINE coverage
  {oldest supported, newest 3.x, newest major}, not patchlevel coverage.
- PR tier: boundary lines × tier-1 platforms (< 10 min). Weekly: full
  lines × all platforms. Release: exhaustive.
- `concurrency` group per workflow+ref with `cancel-in-progress: true`;
  preflight smoke gates the matrix spawn; `fail-fast: false`; caches
  keyed by content hash; upstream-drift-prone heavy legs
  `continue-on-error` with weekly triage; shared setup in composite
  actions.

## 7. Cross-repo triggers

`repository_dispatch` via the `TEBAKO_CI_PAT_TOKEN` secret (existing
mechanism; no new secrets). Bot PRs use the PAT so pull_request CI fires.

## 8. Runtime retirement (locked 2026-07-26)

Factory releases are KEEP-FOREVER: no deletion, no retention clock. A
manifest/runtime_ref pinning a missing runtime (typo, pre-release ref)
fails with the named exit-69 class error plus a hint to inspect
available versions — never a silent fallback to a different runtime.
Cache GC stays user-driven (`tebako cache prune`).

## 9. The toolkit factory: the `tebako-packages` org (locked 2026-07-26)

GitHub releases are per-repo tag namespaces — a single ports repo would
force every tool into one version line. The toolkit factory is therefore
the **conda-forge feedstock model**: a dedicated `tebako-packages`
GitHub org with ONE REPO PER PACKAGE, each owning its recipe, patch
sets, and release line:

```
tebako-packages/inkscape/         # one repo per package (a "feedstock")
  Tebakofile            # upstream url+sha256, versions, build system,
                        # link mode, deps (other toolkits), platforms,
                        # exclude (imaging-time path exclusions)
  patches/              # per-version patch sets, ruby-factory naming rules
  manifests/            # payload manifest templates (provides/exec tier)
  .github/workflows/    # build matrix per triplet + boot-smoke + release
tebako-packages/index/            # the catalog: a registry-of-registries
  tpkg-registry.yaml    # lists each package's registry ref + summary
```

- **Release lines**: per-repo tags — `<upstream-version>` (e.g. `1.3.2`),
  packaging revision only for a re-release of the same upstream
  (`1.3.2-2`). This is the toolkit grammar; the wrapper-factory runtime
  tag grammar is separate and owned by §4a (`v<line>` or `v<line>-<N>`,
  N >= 2). Releases carry the per-triplet payload artifacts +
  that repo's `tpkg-registry.yaml` (default-branch root, or pinned as
  an artifact — spec 04 §2).
- **References**: `tfs:github:tebako-packages/inkscape:1.3.2` (registry
  mode) or `…#inkscape-1.3.2-macos-arm64.tfs` (direct artifact mode).
- **Discovery**: `tebako add-registry tfs:github:tebako-packages/index`
  — one explicit registry exposes the whole catalog; nickname installs
  (`tebako install inkscape@1.3.2`) resolve through it.
- **Recipe axes** (unchanged from the ports model): upstream
  url+sha256, patch sets, build system, link mode → exec tier
  (`dynamic` | `wrapped` | `tfs-native` | `static`), `$ORIGIN/../lib`
  RPATH for dynamic builds, deps on other toolkit payloads via the
  spec-03 requires graph (inkscape → libxml2/poppler payloads).
- **The `exclude:` recipe axis (additive, 2026-10-09, tebako#333):** a
  Tebakofile may carry `exclude:` — a list of globs, payload-root
  relative, in the spec 03 §5 imaging-exclusion grammar — applied when
  the staging tree is assembled (a matching path never reaches the
  imager, so the mechanism is imager-agnostic; an imager carrying the
  grammar may take the same list as repeated `--exclude` flags
  instead). Development-time trees (tmp/, test directories,
  scratch data) stay in the source tree without landing in the shipped
  `.tfs`; the manifest never records the list.
- **Release hosting (locked):** every package's built payloads —
  platform-specific or platform-free (universal) — are published as
  GitHub releases **in the package's own feedstock repo** (artifacts +
  per-asset `.sha256` sidecars + its `tpkg-registry.yaml`; no aggregate
  `SHA256SUMS` / `manifest.json` — tebako#1323). Nothing is hosted centrally:
  the index carries only catalog entries pointing at each feedstock's
  own releases.
- CI per repo: build matrix per triplet (one mechanical leg each),
  boot-smoke per tool, release per (tool × version) with the payload
  manifest filled from the recipe.
- **The proven feedstock line (2026-07-27):** `hello` (native trivial),
  `fontist` (app, triplet-bound), `inkscape` (toolkit, heavy dynamic),
  `metanorma` (the flagship app: 260 gems, inkscape DEPENDS wired,
  full PDF compile through the payload). First reference port: inkscape
  (the metanorma case). Org creation is an owner action; repo/feedstock
  creation then follows the template in `tebako-packages/index`.

## 9a. The lockfile-first press recipe (tebako#1346, locked 2026-12-28)

The author-tier flow: generate an editable `Tebakofile`, review/edit it,
then press the same file. Three verbs share one document grammar (the
press recipe of §9's `--emit-recipe`):

- **`tebako init [dir] [-e <entry>] [-o <path>] [--force] [--print]`** —
  detect the project, infer its runtime requirement, entry point and
  lockfile, and write a commented `Tebakofile` (never clobbering an
  existing file without `--force`). `init` is read-only for the store.
- **`tebako press --recipe <Tebakofile>`** — re-run a committed press
  recipe. The recipe carries `build.press.{root,entry,lockfile,mode,
  format,jail,sign}`, `build.runtime.{engine,requirement}`,
  `provides.executables[0].name` and the top-level `platforms:` legs
  (spec 03 triplets: one leg is the press target, several legs require
  `--platform <triplet>`; `universal` declares none — spec 17 §1a); every
  value the recipe does not name keeps the press default. A malformed or
  unsupported field is a NAMED error, never silently dropped.
- **`tebako press --accept [-r <dir>] [-e <entry>]`** — one step: when no
  `Tebakofile` stands at the project root, run the `init` render, write
  the file, print the engine, entry, requirement and lockfile it chose,
  and press the written file (loaded back through the same recipe
  loader). An existing `Tebakofile` is respected and validated: it is
  never rewritten, and `-e`/`--engine` are refused while it owns those
  fields. Ambiguity still fails named and writes nothing.

**Ownership split.** The lockfile is authoritative for dependency
resolution (the press vendors the closure lockfile-true); the Tebakofile
owns the runtime requirement, the entry point, the exposed command
(shim) name (`provides.executables[0].name`, forged as the payload
manifest's entrypoint name — the primary shim `tebako install` registers
— and naming the package output when `-o` is absent), the jail policy
and the signing declaration (`build.press.sign`: `true` = press-local
key, `false` = the explicit unsigned opt-out; a keyid is per-machine
material and rides only `--sign=<keyid>`, spec 09 §9).

**Detection matrix.** The detector probes, in precedence order:

| Ecosystem | Marker (manifest) | Press-native lockfile | Also recognized (refused by name) |
|-----------|-------------------|-----------------------|-----------------------------------|
| ruby | `Gemfile` (`bin/`, `exe/`, or single root `*.rb` entry) | `Gemfile.lock` (optional; `ruby` directive → requirement) | — |
| node | `package.json` (`bin`/`main`/`index.js` entry; `engines.node` → requirement) | `package-lock.json` | `pnpm-lock.yaml`, `yarn.lock`, `bun.lock` |
| python | `pyproject.toml` (`[project.scripts]` entry; `requires-python` → requirement) | `requirements.txt` | `uv.lock`, `poetry.lock`, `Pipfile.lock`, `pdm.lock` |
| rust | `Cargo.toml` | — | named refusal |
| maven | `pom.xml` | — | named refusal |
| gradle | `build.gradle`, `build.gradle.kts` | — | named refusal |
| dotnet | `*.csproj`, `packages.lock.json` | — | named refusal |
| r | `DESCRIPTION` | — | named refusal |
| julia | `Project.toml` | — | named refusal |

The refusal contract is total: an unsupported ecosystem names the
ecosystem, the marker(s) found and the available press engines; an
unsupported lockfile names the file, its package manager, the press-native
candidate list and the exact export/generate remedy (`uv export …`,
`npm install --package-lock-only`, …); several competing lockfiles in
one ecosystem are an ambiguity refusal listing all candidates; an
ambiguous entry point names every candidate and the `-e <entry>` remedy.
No ambiguous or unsupported case writes a `Tebakofile` or guesses.
