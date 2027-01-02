# Spec 15 — The info surface (payload and package introspection)

Normative specification of how users and tooling inspect payloads (`.tfs`
images) and packed binaries (tpkg executables). Status: SHIPPED
(`crates/tebako-info` + the tfs-cli/tebako-pkg/tebako-cli wiring; the
digest-agreement note in §5). §8's SBOM evidence surface (`tebako sbom`,
CycloneDX 1.6) SHIPPED with tebako#1120.

## 1. Principle

Every artifact in the ecosystem is self-describing (spec 03), and the
info surface must expose ALL of it — container, manifest, declarations,
trust state, and derived facts — in both human and machine form, without
ever mutating the artifact or the cache. Info is read-only; verification
is a named, explicit mode with strict exit codes.

Two MECE surfaces (no third tool):

- **`tfs info`** — standalone payload images.
- **`tebako-pkg info`** — packed binaries (the tpkg container AND its
  slot payloads).

Default output of both stays byte-parity with the C++ oracle where such
parity exists (golden rule); every richer view is an explicit new flag.

## 2. `tfs info <image>` — payload introspection

| flag | meaning |
|------|---------|
| (default) | current summary (parity, unchanged) |
| `--manifest` | pretty-print `/__tpkg__/manifest.yaml` parsed: IDENTITY (kind, name, version, producer, created, source digests, sbom, tree_hash + blob_sha256), signing state, encryption state, annotations |
| `--provides` | kind-specialized PROVIDES: entrypoints (name, path, args_default, runtime_requirement) for app; provides {engine, version, abi_line, platform} for runtime; mount_semantics for data; toolkit provides |
| `--requires` | the DEPENDS graph: each edge as `kind:name:constraint → mount` |
| `--platforms` | `universal` or the triplet list with release-asset-name mapping |
| `--json` | ALL of the above as one JSON document (schema-versioned: `"info_schema": 1`) |
| `--verify` | spec 03 validation: schema-valid manifest, digests well-formed, signing state vs actual signature block; report per check |
| `--backend-json` | backend-level metadata (the existing dwarfs metadata JSON: block sizes, compression, entry counts, uuid/created) |

Derived facts (computed, labeled DERIVED in human mode):
- **shims**: the command names this payload would register (from
  entrypoints).
- **runtime compatibility**: for app payloads, the runtime constraint;
  against `~/.tebako/runtimes` — `satisfied-by: <cached runtime>` or
  `requires-download: <newest compatible>` or `incompatible: <reason>`
  (named, never silent).
- **dependency closure**: payload names reachable via requires (1 level;
  full closure is the dispatcher's job — info stays shallow).

Human mode example:

```
image: metanorma-1.2.3.tfs
  format: dwarfs-t (flatbuffers metadata)  ro  42.1 MB
  kind: app  name: metanorma  version: 1.2.3
  platforms: universal
  digests: blob_sha256 9c37…  tree_hash (none)
  signing: signed (keyid a55a664f8270cd7a)
  encryption: none
  provides:
    entrypoint metanorma → /app/bin/metanorma  runtime: ruby >= 3.3, < 5.0
  requires:
    toolkit:inkscape >= 1.3 → /opt/inkscape
  derived:
    shims: metanorma
    runtime: satisfied-by ruby-3.4.2-0.15.9-macos-arm64 (cached)
```

## 3. `tebako-pkg info <binary>` — package introspection

| flag | meaning |
|------|---------|
| (default) | current trailer dump (parity, unchanged) |
| `--full` | full container report (below) |
| `--slot N` | inspect slot N's payload: format detection + the `tfs info` manifest/provides/requires sections, read through the trailer offsets |
| `--json` | everything as one JSON document (`"info_schema": 1`) |
| `--verify` | strict verification with named exit codes (§5) |
| `--depth 0\|1\|2` | 0 = trailer only; 1 = + slot manifests (default with `--full`); 2 = + backend metadata per slot |

Full container report:

```
package: metanorma (tpkg v1, lean, launcher_abi 1)
  size: 3,842,112 B  trailer: 446 B (166 header + 1 slot × 280)
  bootstrap: 1,825,504 B (portion before slot 0)
  runtime_ref: ruby@3.4.2;tebako=0.15.9 (resolution hint; lean)
  trust: v2-signed, signer a55a664f8270cd7a — Trusted (root 81C7…DFC0)
  slots:
    [0] 2,016,608 B @ 1,825,504  format: dwarfs  mount: /
         kind: app  metanorma 1.2.3  (1 entrypoint, runtime ruby >= 3.3, < 5.0)
    [1] — runtime payload slots are never mounted; lean: none
```

Rules:
- Format per slot: auto-detect through the tfs detection chain
  (dwarfs-t/flatbuffers vs upstream dwarfs/thrift distinguished, squashfs,
  zip, tar) — never trust `format_id` alone (it is a hint; `auto` means
  detect).
- The v1 `format_id = 4` slot is reported as `runtime (legacy role)`
  per spec 02 §6 — role, not format.
- Flags render named: the header shows `, lean` and `, no-install` after
  the tpkg version, and the JSON `package.flags` array carries
  `"lean" | "signed-v2" | "no-install"` (spec 02 §5 — a frozen package
  is introspectable before you try to install it).
- Trust section: signature state (v2 / v1-unsigned), signer keyid, and
  WITH `--verify` the actual verification outcome; without it, state is
  reported as stored, labeled `unverified`.
- `--slot N` reads the image in place via the tfs mount-from-region —
  nothing is extracted.

## 4. Store/system introspection (`tebako info`) and the artifact umbrella (`tebako inspect`)

Two verbs on the product CLI (both SHIPPED; `--json` on every view,
`"info_schema": 1`):

- **`tebako inspect <artifact>`** — the §2/§3 surfaces on the product
  CLI: payload images and tpkg binaries auto-detected (trailer
  presence), the section flags (`--manifest/--provides/--requires/
  --platforms/--slot N/--backend-json`), `--json`, and `--verify` with
  the §5 exit codes. The entrypoint line names the abi line when the
  manifest declares it (`runtime: ruby ~> 3.3.0, abi arm64-darwin-23`),
  and an implementation-narrowed requirement renders its entries as
  `<implementation> <constraint>` (`runtime: ruby mri ~> 3.3.0, abi
  arm64-darwin-23`; an `any_of` list joins its entries ` | `).
- **`tebako inspect <runtime-dir>`** — a runtime cache entry renders the
  contract card (spec 18 §6) and carries the entry's declared
  `capabilities` array (spec 13 §2a): `capabilities`, `capabilities_declared`,
  `ignored_capabilities` and named `diagnostics` in `--json`, the same
  lines in the human form (a legacy manifest reports `(not declared —
  legacy manifest; version heuristic applies)`). It also carries the
  entry's additive `precompiled` block (spec 17 §2.2b): the same
  `precompiled_declared`, `precompiled`, `precompiled_source_date_epoch`,
  `ignored_precompiled_kinds`, `precompiled_diagnostics` and
  `precompiled_error` fields as the capabilities rows, rendered as
  `precompiled: <kind> <path> (…)` lines (an absent block reports
  `(not declared — the interpreter boots cold)`; a torn block reports
  `refused — <named error>` without changing the artifact verdict).
- **`tebako runtime capabilities <engine> [--json]`** — offline: each
  cached runtime entry's declared capabilities, ignored strings and the
  derived default JIT (spec 17 §2.2a), plus the release card's
  `precompiled` block (spec 17 §2.2b; the `precompiled*` fields below
  are additive inside `runtime_capabilities_schema: 1`). `--json` is the
  `runtime_capabilities_schema: 1` machine document (the banner moves to
  stderr); a missing cached runtime for `engine` is the named 69.
- **`tebako info [topic]`** — the machine view of the STORE and, with
  `--remote`, of the world:
  - `system` (bare) — tebako version, platform, home, cached counts,
    store size.
  - `runtimes` — cached runtimes (engine, version, tebako, abi, image,
    size; the additive `precompiled*` fields of spec 17 §2.2b); `--remote`
    adds the runtime factory's release index (tag × ruby × platform ×
    abi × contract).
  - `payloads` — cached payloads (name, version, kind, size, origin);
    `--remote` adds every registered registry's catalog (name, kind,
    versions, default).
  - `shims` — each registered command's dispatch preview: the payload,
    version, and runtime it would run today (read-only resolution).
    (IMPLEMENTED 2026-10-07 — tebako#559: the preview gains the effective
    interp_env map — every declared interpreter-option key with its
    winning value and its provenance layer: `env` / `config` / `package`
    / `payload` / `built-in`, the spec 07 §9.1 chain rendered; a key no
    layer declares renders `built-in` with no value.)
  - `registries` — registered registries and their dispatch-cache
    freshness (fresh/stale/missing/local).
  - `store` — disk usage by section (runtimes/payloads/shims/tmp/…).
- `tebako cache list --json` — cached runtimes and payloads with their
  trust anchors, origins, sizes (extends the existing command additively).
- `tfs info <dir>` on a cache entry — same as the image form (a cache
  entry IS artifacts + markers).

### 4.1 `tebako which <command> [--json]` — resolution explanation (SHIPPED, issue #1351)

`tebako which` answers "what would dispatch actually run, and why?" by
calling the dispatcher's own resolution and plan in cache-only mode
(no side effects, no download, no network). It reports:

- the provider payload and provider kind (`own` / `exposed` / `pinned`)
  plus the version-chain link that won (`env`, `project-file`,
  `user-default`, `registry-default`) with its exact provenance;
- the entrypoint name + in-image path and its runtime requirement;
- the resolved runtime (engine, language version, tebako line, exe and
  env-image paths, cache state `cached` / `lazy-seeding` /
  `zero-runtime`);
- the composed mount set and exec argv;
- the payload's signature state declared by the manifest (`signed` /
  `unsigned`, keyid/mechanism when signed) and the cache trust-anchor
  verdict (`verified` / `mismatch` / `missing` / `invalid-sidecar` /
  `unreadable`).

When the resolution needs a download (no compatible cached runtime, or
a registry default not in the dispatch cache), `which` fails with a
named error (exit 69) naming the exact next command (`tebako install
<payload>@<version>` / `tebako update-registries` / `tebako run
<command>`) instead of fetching.

`--json` emits one `which_schema: 1` document on stdout (banner on
stderr): top-level `which_schema`, `command`, `alias_of`, `provider`,
`provider_kind`, `payload {name, version, image}`, `version_source
{kind, detail, text}`, `entrypoint {name, path, runtime_requirement}`,
`signature {state, keyid, mechanism, trust_anchor}`, `runtime {state,
requirement, requirement_engine, engine, version, tebako_version, exe,
image, cache_state}`, `mounts [{image, slot, mount}]`, `exec_argv []`.
Runtime-own commands (`tebako install <engine>` claims) report
`provider_kind: "runtime-own"` with a `runtime_own {engine, entry}`
object and `payload: null`. Consumer code pins `which_schema`, never
field order; additions are backward-compatible inside schema 1.

## 5. Verification and exit codes

`--verify` / `tebako-pkg validate` run the checks and exit strictly:

| code | meaning |
|-----:|---------|
| 0 | all checks pass |
| 65 | trailer/manifest missing, malformed, or schema-invalid |
| 70 | sha256 mismatch (slot digest vs content, manifest digest vs image) |
| 71 | signature invalid (or unsigned under `--require-signed`) |
| 72 | signer key not in the trusted keyring |

Checks: tpkg structural validation (spec 02 §6) → per-slot sha256 (v2) →
signature (v2) → manifest schema validation per slot → digest agreement
(manifest blob_sha256 vs image bytes when declared) → **entries
cross-check** (the L2 package manifest's `entries[]` against the
referenced slot payload: every `entries[].entrypoint` path must exist in
the slot's image — one read-only mount per referenced slot — and every
`entries[].name` must match a DECLARED entrypoint of that payload's L1
`provides.entrypoints[]` / toolkit `provides.executables[]`; the name
facet is reported "unchecked", never failing, when the slot carries no
usable L1 manifest — pre-manifest packages stay valid. A slot-less entry
(the spec 23 §13 pointer-package form) skips: its shared slice is
resolved and checked at run time. Exit 65 on a dangling path, an
undeclared name, a slot index beyond the container's slots, or an entry
naming a runtime-role slot).

> **Digest-agreement note (implementation finding).** The agreement check
> compares the declared `blob_sha256` against the actual image bytes. A
> manifest embedded in the image it describes cannot name that image's
> digest (the field would have to hash its own bytes — a fixed point no
> producer can reach), so for self-embedded manifests the check in
> practice detects a manifest naming a DIFFERENT blob (tamper or staleness
> evidence), and a clean `--verify` is reached by plain images and by
> packages whose slots carry no manifests. A producer-side rule (digest
> computed over the image with the manifest excluded, or the field made
> advisory) is a spec-03 follow-up; the info surface implements the check
> as written and reports it precisely.

## 6. Machine contract (JSON)

One JSON document, `"info_schema": 1`, keys: `artifact` {path, kind:
package|image, size}, `package` {version, flags, launcher_abi,
runtime_ref, bootstrap_bytes, trailer_bytes}, `trust` {state, keyid,
outcome}, `slots[]` {index, offset, size, format, detected_format, mount,
manifest…}, `manifest` (spec 03 mapped 1:1), `derived` {shims[],
runtime_compat, dependency_names[]}, `checks[]` (--verify only: {name,
result, detail}). JSON consumers pin to `info_schema`, not to field order.

## 7. Non-goals

No mutation (set/edit belongs to tebako-pkg surgery), no full dependency
closure resolution (dispatcher), no network fetches (info is local-only;
`--verify` against the keyring never downloads keys).

## 8. The SBOM evidence surface (`tebako sbom`) — SHIPPED (tebako#1120)

**Status block (tebako#1120, tracker tebako#1124).** The verb and this
section are the SBOM arc's keystone: CycloneDX 1.6 is the primary
format; SPDX is DEFERRED until a consumer asks with evidence (the arc's
standing rule) — **now SHIPPED as SPDX 3.0.1 JSON-LD** via
`--format spdx` for the same inventory (spec 53 §3: one inventory, two
serializations; schema card `docs/spec/schemas/spdx-3.0.schema.json`). The runtime artifacts' own SBOMs (env image inventory +
the link-unit exe's crate set captured at factory build time) are §8a
(SHIPPED, tebako#1121); the vulnerability-scan process that consumes
these documents is tebako#1123's — SHIPPED as
`docs/vulnerability-process.md` (the weekly `vuln-scan` workflow in
tebako-packages/index scans the SBOM of record per feedstock and files
one rolling findings issue per feedstock repo).

`tebako sbom` emits a **CycloneDX 1.6 JSON** bill of materials for one
payload — read-only, local-only, and deterministic by construction:

```
tebako sbom <image.tfs | name[@version]>
            [--closure <path>] [--ecosystem gem|pypi|npm|cargo|generic]
            [--triplet <triplet>] [--out <path>] [--random-serial]
```

- **Target**: a `.tfs` image path (mounted through the tfs detection
  chain — nothing is extracted), or an installed payload's
  `name[@version]` resolved read-only against the machine store (an
  exact version, else the name's newest installed; a miss is the named
  error, never a guess — `tebako info payloads` lists the cache).
- **Identity**: the payload's in-image `/__tpkg__/manifest.yaml` is the
  authoritative identity (kind, name, version, the `kind: language`
  require edge's engine, the single declared platform when exactly one).
  An image without a readable manifest falls back to the filename's
  `<name>-<version>…` stem, loudly; a stem with no version segment is a
  named error (exit 65).
- **Inventory — complete mode**: `--closure <path>` carries the
  feedstock's closure file — the complete transitive artifact inventory
  (`<artifact> <sha256>` or the sha256sum-shaped `<sha256> <artifact>`
  spelling; the hash column is recognized BY SHAPE — 64 hex — never by
  position, so both spellings parse through one grammar; `#` comments
  and blank lines skip). Each row maps to one component under the
  ecosystem grammar below; every component carries the closure's
  sha256 in its `hashes` array (`tebako:closure:complete=true`).
- **Inventory — degraded mode**: with no closure, the inventory degrades
  to the image's own gem specifications (`specifications/*.gemspec`, or
  the staged runtime layout's `lib/ruby/gems/<v>/specifications/`):
  name + version + licenses only — **no per-artifact hashes, and
  completeness is NOT claimed** (`tebako:closure:complete=false`, and a
  CycloneDX annotation against the payload's bom-ref says so in words).
  An image carrying no parseable gemspecs refuses with the named error
  pointing at `--closure` (exit 65).
- **Ecosystem mapping** (the component's purl and type): the explicit
  `--ecosystem` flag first, then the manifest's language engine
  (`ruby`→gem, `python`→pypi, `node`→npm), then `generic` with a loud
  note — never a silent guess.

| ecosystem | purl type | component type | name rule |
|-----------|-----------|----------------|-----------|
| gem | `pkg:gem/` | library | `<name>-<version>[-<platform>]`; the FIRST dash-segment starting with a digit opens the version |
| pypi | `pkg:pypi/` | library | PEP 427 wheel stem; the name is PEP 503-normalized (lowercase, `[-_.]+`→`-`); the tag triplet is evidence, never purl |
| npm | `pkg:npm/` | library | scoped names keep `/`; the leading `@` percent-encodes |
| cargo | `pkg:cargo/` | library | the same digit rule |
| generic | `pkg:generic/` | application | native tools/binaries |

  Purls are canonical `pkg:<type>/<name>@<version>` — qualifiers (gem
  platform, wheel tags) ride as component properties
  (`tebako:gem:platform`, `tebako:pypi:tags`) because vulnerability
  consumers match on name+version. Identical purls from distinct
  artifacts keep the canonical purl and get disambiguating bom-refs
  (`<purl>#artifact-N`) — the schema's bom-ref uniqueness law.
- **The document**: `metadata.component` is the payload itself (type by
  kind: app/toolkit→`application`, runtime/language→`platform`,
  data→`data`; the image's own sha256 in `hashes`; properties
  `tebako:payload:kind`, `tebako:triplet`, the manifest's signing state
  as `tebako:payload:signing`, the language engine when declared);
  `metadata.tools` is the emitting tebako version; `dependencies` is
  flat (the payload depends on every component — intra-ecosystem edges
  are the lockfile's knowledge, not the closure's); when the target was
  store-resolved, the store's `.origin` marker rides as a
  `distribution` external reference. **The SBOM DESCRIBES — it never
  anchors trust**: verification stays spec 09's chain (the `.asc`
  signature, the signed per-asset sidecars); the signing-state
  property is the manifest's declaration, not a verification outcome.
- **The determinism law**: components sort by purl then hash; the
  `serialNumber` is a NAME-BASED UUID (v5 shape) derived from the
  document's identity content (payload purl + triplet + every
  component's purl/hash); the timestamp reads `SOURCE_DATE_EPOCH` when
  the operator pins it (the press's reproducibility convention — the
  same variable the image writer reads), the wall clock otherwise. Two
  runs on unchanged inputs are byte-identical. `--random-serial` opts
  into a per-run v4 serial (an identifier, never a token).
- **Exit codes** (the info surface's grammar): 0 emitted; 64 usage;
  65 target/closure/image/manifest malformed or missing, empty
  inventory, unparseable gemspec set; 74 I/O (store read, file
  read/write).

Consumer proof: `osv-scanner --sbom=<file>` parses the emitted document
(the metanorma closure's ≈237 components is the arc's acceptance case);
the vulnerability mapping itself is downstream tooling's job
(tebako#1123), never the verb's.

## 8a. The runtime-artifact family (`--runtime` / `--runtime-exe`) — SHIPPED (tebako#1121)

**Status block (tebako#1121, tracker tebako#1124).** A runtime release
pair (the interpreter exe + its env image) gets its own two documents,
emitted lane-agnostically from the published artifact files. The §8
payload lane is unchanged: a `kind: runtime` image through it keeps the
degraded discipline (the bundled specifications class only) and now
prints a stderr pointer at `--runtime`. The exe's crate inventory is
captured AT BUILD TIME and rides inside the link-unit tarball (spec 13
§5a) — the verb never re-derives a build's resolution after the fact,
so a release cannot silently drift from the build's real crate set.

The two documents are named after the artifact files themselves (the
family's naming rule): `<env-image-file-name>.cdx.json` and
`<exe-file-name>.cdx.json` — e.g.
`tebako-runtime-0.17.15-ruby-4.0.9-macos-arm64.tfs.cdx.json` and
`tebako-runtime-0.17.15-ruby-4.0.9-macos-arm64.cdx.json` (the windows
artifact keeps its suffix: `….exe.cdx.json`).

**The verb grammar** — three forms, the mode grammar validated before
any I/O (violations are exit 64):

```
tebako sbom <image.tfs | name[@version]> [--closure <path>] [--ecosystem …] [--triplet <triplet>] [--out <path>] [--random-serial]
tebako sbom --runtime <env-image.tfs> [--triplet <triplet>] [--out <path>] [--random-serial]
tebako sbom --runtime-exe <exe> --crates <crate-inventory.json> --version <ver> [--name <name>] [--engine <engine> --engine-version <ver>] [--triplet <triplet>] [--out <path>] [--random-serial]
```

`--runtime` and `--runtime-exe` are mutually exclusive; the exe mode
requires `--crates` + `--version`; `--crates`/`--name`/`--engine`/
`--engine-version` are forbidden outside it; `--closure`/`--ecosystem`
are forbidden in both runtime modes (each mode's inventory source is
fixed, never mixed). The runtime modes take PATHS, never store
references.

**The env-image document** (`--runtime`):

- **Target and gate**: the env image file, mounted through the tfs
  detection chain (never extracted). It must carry a readable
  `/__tpkg__/manifest.yaml` declaring `kind: runtime`; a non-runtime
  kind or a manifestless image is the named refusal (exit 65), pointing
  at the payload lane.
- **Subject**: the image itself — type `platform`, the manifest's
  identity name+version, `pkg:generic/<name>@<version>`, the image's
  sha256 in `hashes`; properties `tebako:payload:kind=runtime`,
  `tebako:triplet` (the flag, else the manifest's declared platforms),
  `tebako:runtime:engine` / `tebako:runtime:engine_version`.
- **Components — the interpreter build**: one component per engine
  entry the manifest's runtime provides declares (type `platform`,
  `pkg:generic/<engine>@<version>`; properties
  `tebako:runtime:abi_line`, `tebako:runtime:platform`, and — when the
  manifest's `built_from` declares them — `tebako:runtime:src_sha256`
  and `tebako:runtime:patch_set`). NO binary hashes: the interpreter is
  statically linked into the exe, so its build facts are the source pin
  and the patch set; the stdlib tree is the interpreter's own versioned
  content, represented by this component. Engine entries that differ
  only by platform dedup to one row.
- **Components — the gem inventory**: the image's GEM_HOME
  specifications, BOTH classes — the bundled `specifications/*.gemspec`
  (`tebako:gem:default=false`) and the interpreter's own default gems
  `specifications/default/*.gemspec` (`tebako:gem:default=true`); the
  class is a property, never a purl facet. Name + version + licenses
  only, no per-artifact hashes. An image with no gem layout emits the
  interpreter-only document — never a refusal (a non-ruby runtime is a
  first-class shape).
- **The completeness frame**: `tebako:sbom:inventory-source=
  runtime-image` and `tebako:closure:complete=false` — NEVER "complete"
  in the closure sense, because no hashed closure exists for a runtime
  image. A CycloneDX annotation against the subject names what the
  inventory honestly IS: the interpreter build description (engine,
  version, source pin / patch set), the gem counts per class, the
  no-closure framing, and the sibling exe document's role (the exe's
  vendored crates, captured at build time).

**The exe document** (`--runtime-exe`):

- **Subject**: the exe itself — type `platform`, the EXE's OWN sha256
  in `hashes` (the capture's crates are re-subjected to the shipped
  bytes). `--version` is REQUIRED (the bytes carry no recoverable
  version); the name defaults to the exe's file name minus a windows
  `.exe` suffix (a suffix strip, never the asset-name grammar), `--name`
  overrides. Properties: `tebako:payload:kind=runtime`,
  `tebako:capture:package` + `tebako:target` (from the capture),
  `tebako:platform` (from `--triplet`, when given),
  `tebako:runtime:engine` / `tebako:runtime:engine_version` (from the
  flags, when given).
- **Components**: the capture's crate set under spec 13 §5a's mapping
  (`pkg:cargo/<name>@<version>` purls, the registry checksum in
  `hashes` when present, the license expression, the
  `tebako:crate:source` property for non-registry sources).
- **The graph is EXPLICIT**: the capture's own dependency edges plus
  one root edge from the subject to the capture's root crate — never
  the payload lane's flat form.
- **The completeness frame**: `tebako:sbom:inventory-source=
  cargo-resolution-capture`, `tebako:closure:complete=true` — the
  capture IS the build's full normal+build resolve closure, so
  completeness holds by construction; NO annotation.
  `tebako:capture:tool` / `tebako:capture:tool_version` name the
  capture's generator.

**The capture artifact** (`crate-inventory.json`, `capture_schema: 1`).
The exe document's second input and the no-drift wire: the capture is
emitted INTO the staged link-unit tree before the tar (spec 13 §5a), so
one tarball hash covers the staticlibs AND the inventory their build
resolved. The grammar's single owner is the `tebako-sbom` model crate's
`capture` module; `sbom-cargo --inventory-only` is the single
generator — the same `cargo metadata --filter-platform` + `Cargo.lock`
inputs the release pipeline's own documents consume, so the capture and
the tarball's `.cdx.json` are two serializations of ONE resolution.
Members: `capture_schema`, `tool`, `tool_version`, `package`, `target`,
`root`, `components[]` (`name`, `version`, `purl`, `sha256`|null,
`license`|null, `source`), `edges[]` (`ref`, `depends_on[]`). The
`source` vocabulary mirrors §8's mapping: `workspace` (cargo's null) ·
`registry` (the registry+/sparse+ spellings) · the verbatim `git+…` /
`path+…` strings. The consumer gates FAIL-CLOSED on `capture_schema`
(an unsupported version is the named error, exit 65) while tolerating
unknown MEMBERS (additive evolution inside a schema version); an empty
component set or a root naming no component is malformed.

**Determinism and exit codes**: §8's determinism law applies unchanged
to both documents (components sort by purl, the serial derives from the
document's identity content, the timestamp pins to `SOURCE_DATE_EPOCH`)
— two runs on unchanged inputs are byte-identical. Exit codes are §8's
grammar: 0 emitted; 64 usage (the mode grammar); 65 target/capture/
manifest malformed or missing, wrong-kind image, unsupported capture
schema; 74 I/O.

## 8b. The CBOM (`tebako sbom --crypto`) — SHIPPED (tebako#1425)

**Status: SHIPPED.** `tebako sbom <subject> --crypto [--pqc-profile
hybrid|cnsa2]` emits the **CycloneDX 1.6 cryptography BOM** for the
same subject the SBOM lanes describe (payload, `--runtime`,
`--runtime-exe`): the same subject identity, the same exit codes, the
same determinism law (`bom-ref`s sort, the serial is content-derived,
the timestamp reads `SOURCE_DATE_EPOCH`). The document is a CycloneDX
1.6 BOM whose `components[]` are `cryptographic-asset` entries with the
crypto extension (`cryptoProperties.assetType` = `algorithm` or
`protocol`; `algorithmProperties` carries the primitive, parameter set,
crypto functions, and the classical / NIST-quantum security levels;
`protocolProperties` carries the protocol type, versions and cipher
suites). Structural gate: `docs/spec/schemas/cbom.schema.json` (draft
2020-12), which the emitted document validates against in tests. Owner:
`crates/tebako-sbom/src/cbom.rs`; the CLI verb: `crates/tebako-cli/src/sbom.rs`.

The inventory is the product's own cryptography — the algorithms and
protocols the tebako trust, image and delivery path applies, each with
its `evidence.occurrences` (the places it is used) and a
`tebako:quantum-safe` property (`yes` / `no` / `unknown`): the classical
Ed25519 arm, the hybrid composite ML-DSA-65+Ed25519 arm, the CNSA 2.0
profile arm ML-DSA-87+Ed448 (ML-DSA-87 and its Ed448 half), SHA-256 /
SHA-384 / SHA-512 / SHAKE256, BLAKE3 (limnifs drops), AES-256-GCM,
HKDF-SHA256, X25519 and the TLS 1.3 transport. `metadata.properties`
records `tebako:pqc-profile` (`hybrid` when the flag is absent).
`--pqc-profile` without `--crypto` is a usage error (64); an unknown
profile is a named usage error. The CBOM is also the compliance
bundle's `cbom.cdx.json` evidence (spec 45).

## 8c. The composite SBOM (`tebako press --sbom`) — SHIPPED (tebako#1475)

**Status block (tebako#1475).** A developer pressing a payload gets a
**complete SBOM for the artifact they built** — as a build-artifact
sidecar and **embedded in the payload image** for verification —
composed from three sources: the **payload closure** (`tebako sbom
<image>`'s inventory), the **runtime pair** the press selected
(interpreter exe + env image, their own §8a documents) and the **tebako
build stack** (the bootstrap, the link-unit/driver/tfs, the preload
shims). Owner: `crates/tebako-sbom/src/compose.rs` (the merge grammar);
the press wiring: `crates/tebako-cli/src/sbom.rs` +
`crates/tebako-cli/src/lib.rs`; the verifier:
`crates/tebako-verify/src/sbom.rs`.

**The verb grammar:**

```
tebako press … --sbom [--sbom-runtime <cdx.json>]… [--sbom-stack <cdx.json>]… [--no-sbom-embed]
tebako sbom <image.tfs> [--no-embedded] [--format cyclonedx|spdx] [--out <path>]
tebako sbom <image.tfs> --verify
tebako-verify sbom <sbom.cdx.json> [--manifest <manifest.yaml> --subject <tree-hash>] [--json]
```

**Inputs (MECE, never a silent guess):**

- **payload closure** — the pressed payload image's own document
  (§8's lane; the degraded gemspec inventory when no publication
  supplied a hashed closure, `tebako:closure:complete=false`).
- **runtime pair** — `--sbom-runtime <cdx.json>` documents (repeatable),
  else the `<artifact>.cdx.json` sidecar a runtime release publishes
  beside the exe / env image in the store (the §8a naming rule), else a
  **root-only synthesized source** (the artifact's own sha256 as a root
  component with `tebako:sbom:inventory-source=synthesized-root` and an
  annotation naming the absence — never a silent omission). A supplied
  runtime SBOM whose subject name is neither the resolved exe nor its
  env image is refused by name (exit 65).
- **build stack** — `--sbom-stack <cdx.json>` documents (repeatable),
  else the bootstrap's adjacent `.cdx.json`, else the root-only
  synthesized source. A stack document whose subject is the press's
  bootstrap is digest-checked; other stack pieces (link-unit, preload)
  are recorded as declared (`expected_subject_digest: None`).

**The subject digest is the payload's tree hash — the fixed point.** The
composite's `metadata.component` is the pressed payload: the manifest's
identity name+version, `pkg:generic/<name>@<version>`, `hashes` SHA-256 =
the payload's **tree hash** (spec 03 §7: the merkle root excludes
`/__tpkg__/`), and property `tebako:sbom:subject-digest` =
`tree_hash:sha256:<hex>` naming what the digest is (a `file_sha256`
subject — a whole artifact's bytes, the payload-only lane — carries the
same property with `file_sha256`). Writing the SBOM into `/__tpkg__/`
therefore never moves the digest it describes: the embed is a true fixed
point, and a re-image stamps the same tree hash.

**The merge (the composer's grammar):**

- every source's `metadata.component` becomes a **group root**
  component (`tebako:sbom:root=true`, `tebako:sbom:group=<role>`
  (`payload` | `runtime-exe` | `runtime-image` | `stack`),
  `tebako:sbom:source=sha256:<source document digest>`,
  `tebako:sbom:label=<label>`); a root whose purl would collide with the
  subject's takes the qualifier `?tebako_group=<role>`;
- every source's `components[]` ride with the same `tebako:sbom:group` /
  `tebako:sbom:source` properties — a component always names the source
  document it came from; exact duplicates collapse;
- `dependencies` (the explicit form): the subject depends on **every
  group root** (payload image, runtime exe, runtime env image,
  bootstrap, link-unit, …) and each group root depends on its own
  source's components; every other component depends on nothing (the §8
  flat closure rule); edges render sorted by ref, `dependsOn` sorted;
- `metadata.properties`: `tebako:sbom:composition=composite`,
  `tebako:sbom:source-count=<n>`, `tebako:closure:complete` (`true` only
  when EVERY source claimed it), and one `tebako:sbom:source` entry per
  merged source — `<role>:<label>:sha256:<source document digest>` — the
  audit trail of exactly which documents were merged;
- one `annotations[]` entry per merged source against the subject's
  bom-ref, naming the source document, its digest and the artifact it
  described.

**Subject-digest mismatch is a named refusal.** A supplied SBOM whose
subject carries a digest other than the described artifact's digest (the
runtime exe / env image / bootstrap file, hashed at press) is
`ComposeError::SubjectDigestMismatch` — exit 70, naming the source, the
subject, the declared digest and the expected one. A source with no
subject digest at all is refused too (`SourceDigestMissing`, exit 65).
Never a silent merge, never a silent fallback.

**Outputs:**

1. the **sidecar** `<output>.cdx.json` beside the pressed package, plus
   its trust anchor `<output>.cdx.json.sha256` (the sha256sum grammar
   `<hex>  <basename>`);
2. the **embedded** `/__tpkg__/sbom.cdx.json` inside the payload image —
   the same document byte for byte — and `identity.sbom.ref:
   /__tpkg__/sbom.cdx.json` in the embedded manifest (spec 03 §2.1);
   `--no-sbom-embed` writes the sidecar only.

**Determinism.** Sources render ordered by (role, label, document
digest); components sort through the emitter's own order (purl, digest)
with the emitter's bom-ref allocation shared by the composer
(`tebako_sbom::component_refs`); the serial is content-derived; the
timestamp honours `SOURCE_DATE_EPOCH`. Two presses on unchanged inputs
with `SOURCE_DATE_EPOCH` pinned are byte-identical.

**Reading and verifying:**

- `tebako sbom <image>` **reads the embedded composite** when the image
  carries one (§8c's document verbatim; `--format spdx` re-renders it
  through the one emitter, `ParsedBom::into_document` + `emit_spdx`,
  spec 53 §3). `--no-embedded`, `--closure` or `--ecosystem` regenerates
  the payload-only document instead; an image with no embedded SBOM
  generates as before.
- `tebako sbom <image> --verify` validates the embedded composite
  against the image: the manifest parses and `identity.sbom.ref` is the
  embed location; the manifest's `identity.digest.tree_hash` equals the
  **recomputed** merkle root (`tebako-info`'s `check_tree_hash`, never
  the declaration alone); the SBOM subject's sha256, name and version
  are the payload's; `tebako:sbom:subject-digest` names the same digest;
  every `tebako:sbom:source` record has a group root carrying that
  digest with a digest of its own; every component names a recorded
  source; the subject's dependency edge names the group roots. Every
  refusal is named (evidence class 83, manifest class 65, I/O 74).
- `tebako-verify sbom <sbom.cdx.json> [--manifest <manifest.yaml>
  --subject <tree-hash>] [--json]` — the standalone offline validator
  (`crates/tebako-verify/src/sbom.rs`): the document checks always, the
  embedded round trip when the manifest and the image's tree hash are
  handed in. The same module is the `tebako-verify policy
  --require-sbom` gate's source of truth (spec 53 §5): a compliance
  bundle without a verified SBOM evidence file is denied by name.
- `tebako publish` publishes the composite the press embedded as
  `<artifact>.sbom.cdx.json` (the same asset name as before, the
  extended document); `--sbom-payload-only` keeps the payload-only lane.
  A payload published without an embedded composite publishes the
  payload-only document with a loud note.
- the compliance bundle's payload SBOM (`sbom.cdx.json`, spec 45) is
  generated by the payload lane (`prefer_embedded: false`) — its subject
  digest is the artifact file's sha256, which the bundle's own subject
  check cross-checks; the embedded composite stays the image's own
  evidence (`tebako sbom <image>` / `--verify`).

### 8c.1 Layers and owners (taxonomy, tebako#1475)

Every merged component carries `tebako:sbom:layer` — `payload` | `runtime`
| `stack` — in addition to `tebako:sbom:group` (the source role:
`payload`, `runtime-exe`, `runtime-image`, `stack`), `tebako:sbom:label`
and `tebako:sbom:source` (the merged source document's sha256). The
runtime exe and the runtime env image both map to layer `runtime`; the
bootstrap, the link-unit and the preload shims map to `stack`. A scanner
finding is therefore attributable to the **layer** and its **owner**:

| layer | owner (`tebako:sbom:owner` on the group root, `supplier.name`) | subject digest of its sources |
|-------|------------------------------------------------------------------|-------------------------------|
| `payload` | `packager` (the developer) | the payload image |
| `runtime` | the runtime factory / runtime name (the env image's subject name, else the exe's) | interpreter exe sha256 · env image sha256 |
| `stack` | `tebako` | bootstrap sha256 · link-unit sha256 · … |

Each group root carries the owner both as the `tebako:sbom:owner`
property and as the CycloneDX `supplier.name`. `metadata.properties`
records per-layer counts (`tebako:sbom:layer:<layer>:count`), computed
from the components (never typed).

### 8c.2 Sidecar vs embedded: the digest binding (tebako#1475)

Two documents, one component set, two subjects — no SBOM ever states a
digest of the artifact that contains it (spec 03 §7):

- **Embedded** `/__tpkg__/sbom.cdx.json`: `metadata.component` = the
  payload with `hashes` = the payload's **tree hash** (the fixed point
  that excludes `/__tpkg__/` — unchanged by embedding), properties
  `tebako:sbom:placement=embedded`, `tebako:sbom:embedded=<path>`; the
  manifest carries `identity.sbom.ref: /__tpkg__/sbom.cdx.json` and
  `identity.sbom.sha256` = the sha256 of the embedded document's bytes
  (spec 03 §2.1/§7: the manifest pins the SBOM, the SBOM describes the
  payload — no cycle).
- **Sidecar** `<output>.cdx.json` beside the pressed artifact: the SAME
  composed components, graph, annotations and composition aggregate,
  with `metadata.component` = the pressed artifact — `hashes` = the
  artifact file's sha256 (the transport identity), property
  `tebako:sbom:subject-digest = file_sha256:sha256:<hex>`,
  `tebako:sbom:placement=sidecar` — and a `bom`-typed external reference
  `{url: "embedded:/__tpkg__/sbom.cdx.json", hashes: [{alg: SHA-256,
  content: <embedded document sha256>}]}`. `--no-sbom-embed` writes the
  sidecar alone (the reference is replaced by
  `tebako:sbom:embedded=absent`).

The press derives the sidecar from the embedded document's `Document`
(`tebako_sbom::compose::sidecar_of`) — the components are never
recomposed. `tebako publish` publishes the artifact-bound sidecar for
the published payload artifact; the compliance bundle carries the same
sidecar as `sbom.cdx.json` (its subject digest is the payload image's
file sha256 — the digest the bundle's subject cross-check reads).

### 8c.3 Honest completeness: `compositions` (tebako#1475)

The composite emits a CycloneDX 1.6 `compositions[]` entry:
`{bom-ref: "<subject purl>-composition", aggregate, assemblies:
[<group-root bom-refs>]}` — plus the `tebako:sbom:aggregate` metadata
property and the `tebako:closure:complete` property (`true` only for
`complete`). `aggregate` maps the merged sources' declared completeness
(`tebako:closure:complete` of each source document; a synthesized
root-only source is incomplete):

| payload (first party) | runtime + stack (third party) | `aggregate` |
|-----------------------|-------------------------------|-------------|
| complete | complete | `complete` |
| complete | a third-party source incomplete/missing | `incomplete_first_party_only` |
| degraded (gemspecs, no hashes) | complete | `incomplete_third_party_only` |
| degraded | incomplete/missing | `incomplete` |
| any source declared neither | — | `unknown` |

The aggregate follows CycloneDX 1.6's reading — it names the side the
document *represents*: `incomplete_first_party_only` is only first-party
relationships represented (a runtime or build-stack source is missing or
synthesized); `incomplete_third_party_only` is only third-party
relationships represented (the payload inventory is degraded). Never a
silent `complete`; the annotation naming what was missing stays.

### 8c.4 The end-user view: `--summary` and `--layer` (tebako#1475)

```
tebako sbom <image.tfs> --summary
tebako sbom <image.tfs> --layer payload|runtime|stack [--format cyclonedx|spdx] [--out <path>]
```

- `--summary` prints one computed line from the embedded composite:
  `probe 1.2.3 — payload 42 (closure 26); runtime tebako-runtime-ruby 313
  (exe 1, image 312); stack 2.8.114 148; total 503 — composition
  complete`. The counts derive from the document's own layer properties,
  group-root versions/owners and `compositions[].aggregate`; a segment is
  omitted when its layer is absent.
- `--layer <layer>` emits a derived document restricted to that layer's
  components and edges (the subject's edge names only that layer's group
  roots; the metadata carries `tebako:sbom:layer-filter=<layer>`);
  `--format spdx` renders the SPDX 3.0.1 twin of the filtered view
  (spec 53 §3). Absent the flag the layer is a named refusal when the
  image carries no embedded composite.

Both read the embedded SBOM only (no build tools, no runtime download).

### 8c.5 Verification and policy gates (tebako#1475)

- `tebako sbom <image.tfs> --verify` / `tebako-verify sbom <embedded.cdx.json>
  --manifest <manifest.yaml> --subject <tree-hash>`: in addition to §8c's
  existing checks, the embedded document's sha256 MUST equal the
  manifest's `identity.sbom.sha256` (absent → named failure); the
  recomputed merkle root must equal the manifest's `tree_hash` and the
  SBOM subject's sha256.
- `tebako sbom <image.tfs> --verify --sidecar <artifact.cdx.json>
  --artifact <file>` / `tebako-verify sbom <embedded.cdx.json> --sidecar
  <sidecar.cdx.json> --artifact <file>`: the sidecar's subject sha256
  must be the artifact file's sha256 and its
  `tebako:sbom:subject-digest` must name `file_sha256:sha256:<same>`; its
  `bom` externalReference must be `embedded:/__tpkg__/sbom.cdx.json`
  whose sha256 is the embedded document's bytes actually verified; the
  subject identity (name/version/purl) and the component set (purl +
  sha256 pairs) must be the embedded document's; the sidecar's own
  source trail and dependency graph hold. One named failure per
  mismatch.
- `tebako-verify policy --require-sbom-complete` denies a compliance
  bundle whose SBOM's composition aggregate is not `complete`
  (`observations.sbom_aggregate`); `--require-sbom-layer <layer>`
  (repeatable) denies a bundle whose SBOM carries no components of that
  `tebako:sbom:layer` (`observations.sbom_layers`); `--require-sbom`
  stays (spec 53 §5).

### 8c.6 The tebako stack aggregate (`tebako sbom --stack`, tebako#1476)

**Status block (tebako#1476).** The taxonomy of §8c.1 names three layers
— payload, runtime, **stack** — and until now the stack layer had no
citable aggregate: a tebako release publishes one `.cdx.json` per
shipped asset (spec 13 §5a) and nothing that answers "what is Tebako,
version X, platform T?". The stack aggregate is that one document,
published per shipped triplet as `tebako-<ver>-stack-<triplet>.cdx.json`
(signed and sidecarred like every other release object) and reproducible
offline from the release's own per-asset SBOMs. Owner:
`crates/tebako-sbom/src/compose.rs` (`compose_stack`,
`stack_digest`); the verb: `crates/tebako-cli/src/sbom.rs`
(`stack_sbom`); the release step: `.github/workflows/lib/stack-sbom.sh`.

**The verb grammar:**

```
tebako sbom --stack [<asset.cdx.json>]… [--crate-inventory <crate-inventory.json>]…
                  [--triplet <triplet>] [--version <ver>] [--out <path>]
                  [--format cyclonedx|spdx] [--random-serial] [--json]
```

`--stack` is its own MECE mode: it takes no payload / runtime / crypto /
verify / summary / layer flags (a named usage refusal, exit 64).

**Inputs (MECE, never a silent guess):**

- **per-asset SBOMs** — positional `*.cdx.json` documents: the release's
  published per-asset SBOMs for the triplet (bootstrap, link-unit/driver/
  tfs, preload shims, the CLI and tools; spec 13 §5a). Each is a
  CycloneDX 1.6 document whose subject carries the asset's sha256; its
  label is the subject's `tebako:tool` property (the tool id), else the
  file stem.
- **`--crate-inventory <crate-inventory.json>`** (repeatable) — the
  build-time capture grammar (§8a, tebako-sbom's `capture` module) for a
  stack piece with no published per-asset SBOM. The capture document is
  the source's subject (its own sha256,
  `tebako:sbom:inventory-source=cargo-resolution-capture`), and its
  crates + resolve edges are the source's components.
- At least one input is required (`--stack` with none is a named usage
  refusal, exit 64).

**One release, one identity.** Every per-asset source declares the same
tebako version and the same `tebako:platform`; mixed versions or mixed
platforms are refused by name (exit 65 — never a cross-release merge).
`--version` / `--triplet` pin or assert the identity: a value that
contradicts the sources is refused (exit 65); when omitted the version
is the sources' common version (else this CLI's own version — "the
running release") and the triplet is the sources' common
`tebako:platform` (absent both and `--triplet` → named usage refusal,
exit 64).

**The subject: tebako version × triplet.** `metadata.component` = name
`tebako`, version `<ver>`, purl
`pkg:generic/tebako@<ver>?platform=<triplet>`, properties
`tebako:platform=<triplet>`, `tebako:sbom:placement=release-asset`, and
`tebako:sbom:subject-digest = stack:sha256:<digest>` — the **stack
digest**, a content-derived sha256 over the stack identity content
(`tebako-stack`, the version, the triplet and each source's sorted
`stack:<label>:sha256:<document digest>` line; `stack_digest`). The
stack is a composition, not one artifact's bytes, so its digest names
the merged stack: the same source documents always stamp the same
digest, and any changed document or triplet moves it.

**The merge is the §8c composite grammar, unchanged** (`compose_stack`
shares the merge core with `compose`): every source's
`metadata.component` becomes a group root (`tebako:sbom:group=stack`,
`tebako:sbom:layer=stack`, `tebako:sbom:owner=tebako` + `supplier.name`,
`tebako:sbom:label`, `tebako:sbom:source=sha256:<document digest>`);
every source's `components[]` ride the same layer/group/source marks.
A component several stack assets share — the same crate (purl, sha256,
licence, type) in two per-asset SBOMs — is **one** component: the stack
aggregate is the stack's ingredient list, so the shared component
carries one `tebako:sbom:source` value per source that ships it
(sorted), its bom-ref is its bare purl, and every contributing group
root depends on it (the press composite's per-source attribution is
unchanged — there each source is a different layer's artifact);
`dependencies`: the subject depends on every group root, each group root
on its own source's components; `metadata.properties`:
`tebako:sbom:composition=stack`, `tebako:sbom:source-count=<n>`, one
`tebako:sbom:source` entry per merged source, the computed
`tebako:sbom:layer:stack:count`, `tebako:sbom:aggregate` and
`tebako:closure:complete`; one `annotations[]` entry per merged source.

**Honest completeness.** The stack document has no first-party payload
side: its `compositions[]` aggregate is `complete` only when EVERY
source claimed completeness (`tebako:closure:complete=true`), `unknown`
when a source declared neither, `incomplete` otherwise. Never a silent
`complete`.

**Determinism.** Sources render ordered by (role, label, document
digest), components through the emitter's own order, the serial is
content-derived and the timestamp honours `SOURCE_DATE_EPOCH` (the
release pipeline pins the tag commit's epoch). `tebako sbom --stack` on
the release's per-asset SBOMs with `--version`/`--triplet` reproduces
the published `tebako-<ver>-stack-<triplet>.cdx.json` byte for byte;
`--format spdx` renders the SPDX 3.0.1 twin through the one emitter
(spec 53 §3). `--json` prints a machine-readable stack report object
(`name`, `version`, `triplet`, `purl`, `digest`, `components`,
`sources`, `aggregate`, `out`) on stdout and therefore requires
`--out` (the document itself is already CycloneDX JSON).

**The release asset:** `tebako-<ver>-stack-<triplet>.cdx.json`, one per
shipped triplet, composed in `release.yml`'s finalize job by
`lib/stack-sbom.sh` from the release's own published per-asset SBOMs
(each downloaded and checked against the leg's sign-then-hash
`.cdx.sha256` fragment), with its per-asset `.sha256` sidecar (the
finalize sidecar grammar), the `.asc` / `.pqc.asc` arms through
`lib/sign-release.sh` and an SLSA provenance attestation — spec 13 §5a
carries the pipeline wiring and the counts.

**Default `--sbom-stack` source for `tebako press --sbom`.** The
bootstrap store entry (`bootstraps/<ver>-<triplet>/`, spec 19 §4)
carries the release's stack SBOM fetched sha256-verified against its
`<asset>.sha256` sidecar alongside the bootstrap binary. When a press
has no explicit `--sbom-stack`, the stack document beside the bootstrap
IS the stack source of the composite: its components are merged inline
(no network needed to read the composite afterwards), its digest is
recorded in `metadata.properties` (`tebako:sbom:source =
stack:tebako@<ver>:sha256:<document digest>`), and it covers the
bootstrap (no root-only synthesized bootstrap source). An explicit
`--sbom-stack` always wins; a release without the asset (an older
release), an offline press without the cached file or a `--bootstrap`
outside the store keeps the pre-existing per-artifact fallback
(synthesized root-only source, `tebako:sbom:inventory-source=
synthesized-root`).

**Consumer × document.** The three-layer taxonomy of §8c.1 read from the
consumer's side:

| Consumer | Reads | Why |
|----------|-------|-----|
| end user / operator | embedded composite (`tebako sbom ./pkg`, `--summary`) | what am I running, and who owns each finding |
| enterprise / government compliance (CRA, air-gap) | sidecar composite + signature (+ VEX, airgap bundle) | artifact-bound, signed, offline-verifiable |
| distributor | payload layer + sidecar composite as build artifact | their own supplier obligation; they never re-author runtime/stack |
| auditor of Tebako itself | `tebako-<ver>-stack-<triplet>.cdx.json` (or `tebako sbom --stack` offline on the same per-asset SBOMs) | what Tebako ships, once per release — bootstrap, link-unit/driver/tfs, preload shims, the Rust crate graph (dwarfs-t-rs, rnp-src, botan-src, …) |
| runtime factory | its own `<runtime>.cdx.json` / `.tfs.cdx.json` | already published; becomes an input |
