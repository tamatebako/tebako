# Precompiled interpreter state in runtime env images

Status: **product-side contract SHIPPED; factory emission and bench
calibration PLANNED** (tebako#1439). This page is the contract the
runtime factories implement
(`tamatebako/tebako-runtime-{ruby,python,node,openjdk,jruby,dotnet}`):
the manifest block the product reads, the interaction rules, the
determinism gate, and the per-engine build recipes. The normative
semantics live in spec 17 §2.2b; the schema card is
`docs/spec/schemas/runtime-manifest.yaml` MINOR 5.

## Why

Most of a runtime line's first response is the interpreter's own boot —
a cold parse/compile of code that is fully determined by the pins
(java: 1.44 s cold baseline on the JVM line). That work is precomputable
at factory time and survives into the env image as ordinary in-image
bytes, so the interpreter reads a ready artifact instead of recomputing
it on every boot.

## The manifest block

The runtime release card (the release-index entry) gains the additive
`precompiled` block:

```yaml
precompiled:
  reproducible: true              # required; false is refused by name
  source_date_epoch: 1767225600   # optional: the pinned epoch
  assets:                         # required, non-empty
    - kind: java-cds              # python-pyc | java-cds | node-v8cache |
                                  #   ruby-index | dotnet-r2r
      path: /lib/tebako/precompiled/app.jsa  # in-image POSIX-absolute
      sha256: <64 lowercase hex>  # the archive bytes' digest
      size_bytes: 123456          # optional
      flag: "-XX:SharedArchiveFile="  # optional interpreter default
```

- **Absent = not precompiled**: a legacy or non-precompiled card carries
  no block; the interpreter boots cold exactly as today.
- **One vocabulary, one owner**: the five `kind` strings are fixed;
  unknown kinds are ignored with a named diagnostic (forward
  vocabulary), a duplicate `kind` is refused by name, and every asset's
  `path` is an in-image POSIX-absolute path with no `..` segment.
- **The archives live INSIDE the env image**, at the declared `path`,
  so they are mounted with the image and covered by the image's own
  `.sha256` trust anchor (spec 05 §4 — verification at fetch/install,
  never per run). No separate download, no second trust anchor; the
  card's `sha256` is the factory's recorded digest of the archive bytes.
- **Product reader**: `tpkg::precompiled::Precompiled::parse` (via
  `tpkg::runtime_store::entry_precompiled` /
  `entry_precompiled_in_dir`). The query surfaces `tebako runtime
  capabilities <engine> [--json]`, `tebako info runtimes [--json]` and
  `tebako inspect <runtime-dir> [--json]` expose the additive fields
  `precompiled_declared`, `precompiled` (array of `{kind, path, sha256[,
  size_bytes][, flag]}`), `precompiled_source_date_epoch`,
  `ignored_precompiled_kinds`, `precompiled_diagnostics` and
  `precompiled_error`. The loader, resolver and trust gate read none of
  it.

## Interaction rules

### A default, never a lock

The precompiled state is a performance default. The factory composes the
declared `flag` (e.g. `-XX:SharedArchiveFile=`) into the runtime line's
own environment defaults (the runtime payload's `interp_env` or the
interpreter's baked default). The loader adds NO layer and injects
nothing — spec 17 §2.2's first bullet stands — so the spec 07 §9.1
precedence is unchanged:

```
operator process env  >  operator config (per-tool env:)  >  payload interp_env  >  runtime default (this block)
```

A payload that declares `interp_env` for the engine's option variable, a
config/env value the operator sets, or an explicit interpreter flag in
the visible leading argv always wins. **A payload that overrides
interpreter flags still runs correctly.** No product gate reads the
block; a runtime card carrying it passes the pre-download gate exactly
as one without.

### A stale or mismatched archive is IGNORED BY NAME

The archive is bound to the runtime line that produced it (interpreter
version, ABI, compile options). When the archive's build lineage
disagrees with the running interpreter (engine or ABI version drift — a
compressed-oops, class-layout or bytecode-magic change), the runtime
**ignores the archive and boots cold**, emitting a named one-line
diagnostic that names the archive path and the kind. Never a refusal,
never a boot failure: the archive is an optimization. Each engine's own
loader already performs this check (see the recipes below); the factory
must not ship an archive it has not boot-tested against the exact line,
and must not disable the engine's staleness check.

### Determinism is the factory's gate

- `reproducible: true` is required. The archives carry **no timestamps
  and no random material** (no build ids, no UUIDs, no wall-clock mtimes,
  no unordered directory iteration, no ASLR-derived seeds).
- Pin `SOURCE_DATE_EPOCH` for the whole archive build and declare it as
  `source_date_epoch` when useful (spec 52's reproducibility block
  carries the same epoch pin for the image itself).
- The factory gates on **twin-run byte-identical archives** (build twice
  from the same inputs, compare sha256). A `reproducible: false`
  declaration is refused by name at read: an archive whose bytes are not
  reproducible is stale by construction.

### A torn block is refused by name at read

Not a map; a missing or non-bool `reproducible`; `assets` missing,
empty or not a list; an asset without a usable `kind`, `path` or
`sha256`; a bad `size_bytes`/`flag`/`source_date_epoch`; a duplicate
`kind` — each is a named error naming the entry and the offending
field, and the block declares nothing (never a silent drop). The runtime
card itself is NOT refused: the block is advisory, so `tebako inspect
<runtime-dir>` still reports the pre-download gate's verdict and prints
the named refusal on its `precompiled:` line.

## Per-engine factory recipes

Each recipe names: the kind, where the archive goes in the env image,
the interpreter default that consumes it, how determinism is achieved,
and the engine's own staleness behaviour (ignored by name). The
factories own the exact commands; the names below are the contract
surface the product and the bench rows refer to.

### Python — `python-pyc`

- **What**: the whole stdlib and site-packages precompiled with
  `compileall` (`.pyc` under `__pycache__/`, inside the env image).
- **Build**: run the target interpreter over the staged tree with
  `python -m compileall -q -j 0 <staged>` under a pinned
  `SOURCE_DATE_EPOCH`; prefer the hash-based invalidation mode
  (`--invalidation-mode unchecked-hash` / `checked-hash`) so the `.pyc`
  header carries no mtime/atime, else the timestamp mode's header fields
  must come from the pinned epoch (never the build clock).
- **Determinism**: sorted file walk, pinned epoch, no `__pycache__`
  entries for excluded paths, compare the tree hash across two builds.
- **Default**: none needed — the import machinery finds `__pycache__`
  beside the sources. Emit no `flag` (or an env spelling only if the
  line needs one).
- **Stale/mismatch**: Python validates the `.pyc` header (magic, source
  hash/mtime+size) and transparently recompiles on mismatch — ignored by
  name in the interpreter's own terms.

### Java — `java-cds`

- **What**: an AppCDS archive (`.jsa`) for the runtime image's class
  data (the JDK classes and the line's shared modules), created on the
  factory host against the exact runtime build.
- **Build**: run the line's JVM during the build with
  `-XX:ArchiveClassesAtExit=<path>` (dynamic archive) or
  `-Xshare:dump -XX:SharedClassListFile=<list> -XX:SharedArchiveFile=<path>`.
  Ship the archive at `path` (e.g.
  `/lib/tebako/precompiled/app.jsa`); the class list must be sorted so
  the dump is deterministic.
- **Default**: `flag: "-XX:SharedArchiveFile="` — the runtime's default
  composes `<path>` in. A payload's explicit JVM flags (or
  `JAVA_TOOL_OPTIONS`) still win; an explicit `-Xshare:off` disables it.
- **Determinism**: pinned `SOURCE_DATE_EPOCH`, no build ids, one
  deterministic class list; verify with `-Xshare:on` on a clean check
  machine and re-run to compare bytes.
- **Stale/mismatch**: the JVM ignores an archive built for a different
  JDK build/ABI/class layout, logs the mismatch by name, and boots cold.

### Node — `node-v8cache`

- **What**: a V8 startup snapshot for the line's embedded JS where the
  runtime line supports a custom snapshot (built with `node_mksnapshot`
  against the line's V8), or — where the line does not — a pre-populated
  V8 compile cache for the entry module(s).
- **Build**: snapshot: the factory's `node_mksnapshot` pipeline against
  the exact Node/V8 build. Compile cache: run the entry module once at
  factory time with `NODE_COMPILE_CACHE=<staged cache dir>` and ship the
  resulting cache directory at `path`.
- **Default**: compile-cache form declares the env spelling as its
  `flag` (`NODE_COMPILE_CACHE=`); the snapshot form needs no per-run
  flag (it is baked into the line's build).
- **Determinism**: pinned epoch, sorted cache population walk, no
  machine ids/random salt in the cache metadata; twin-run compare.
- **Stale/mismatch**: the compile cache keys on the Node/V8 version and
  flags — a mismatched cache entry is ignored (and recompiled) by the
  runtime, never a failure.

### Ruby — `ruby-index`

- **What**: a bootsnap-style baked load-path index (the compiled
  load-path cache store) and, where the 4.x line supports stable
  precompiled ISeq, the precompiled ISeq entries the line keys by
  version.
- **Build**: run the line's `bootsnap` precompile/compile over the
  staged gem home and stdlib at factory time; ship the resulting cache
  directory at `path`.
- **Default**: no CLI flag — the line's `RUBYOPT` / `interp_env`
  default loads the index (the factory bakes that default into the
  runtime payload's `interp_env`).
- **Determinism**: pinned epoch, sorted tree walk, cache keys derived
  from content + line identity only; twin-run compare.
- **Stale/mismatch**: bootsnap's cache key includes the Ruby version,
  ABI and compile options — a mismatched index misses by name and the
  interpreter loads from source instead of failing.

### .NET — `dotnet-r2r`

- **What**: a ReadyToRun composite image for the runtime pack's
  framework assemblies.
- **Build**: `crossgen2 --composite` over the runtime pack at factory
  time against the exact runtime version; ship the composite at `path`.
- **Default**: `DOTNET_ReadyToRun=1` (or the composite-path env the
  line's host consumes) as the declared `flag`; explicit app settings
  still win.
- **Determinism**: pinned epoch, deterministic assembly ordering, no
  build ids; twin-run compare.
- **Stale/mismatch**: a composite whose runtime version/ABI disagrees is
  ignored by the host and the assembly JITs — ignored by name, never a
  boot failure.

## Acceptance: what is done and what remains

Product-side (this repository — SHIPPED):

- The `precompiled` grammar + tolerant/strict reader
  (`tpkg::precompiled`, `tpkg::runtime_store::entry_precompiled*`),
  runtime-manifest schema MINOR 5.
- Spec 17 §2.2b, spec 13 §2a, spec 15 §4, spec 27 §11.1; this page.
- Additive query surfaces (`tebako runtime capabilities`, `tebako info
  runtimes`, `tebako inspect <runtime-dir>`) with named refusal for a
  torn block.
- PLANNED covenant rows `first-response.cold.median.{java,python,ruby,
  node,dotnet}` (`benchmarks/covenant.yaml`), carrying the issue's
  targets as prose — no measured number is recorded.
- Tests: schema model round-trip, absent tolerant, malformed refused by
  name, surfaces render, a payload override still wins through the
  interp_env chain (no lock).

Factory-side (PLANNED — the remaining acceptance of tebako#1439):

- Build the per-engine archives deterministically in
  `tamatebako/tebako-runtime-{python,openjdk,jruby,node,ruby,dotnet}`,
  pass the twin-run byte-identical gate, and emit the `precompiled`
  block on each release card.
- Keep the reproducibility verdicts green (no timestamp/random material).
- Let the factory bench legs measure the per-runtime first-response rows,
  move them from `planned:` to `cells:` with calibrated bounds, and
  publish the Python/Node/Ruby improvement; the cold JVM row's
  acceptance is p50 ≤ 0.8 s from the 1.44 s baseline.
