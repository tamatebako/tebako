# Spec 17 — The runtime driver contract (any language)

Normative contract between a tebako runtime (the interpreter binary a
runtime payload provides) and the tebako loader/dispatcher. Language-
agnostic: ruby is the first implementation; python/julia follow this
exact contract (roadmap 22's "add a language" playbook). The driver
executes LINKED into the interpreter exe (factory-built runtimes) or as
the WRAPPER exe of spec 29 (repacked runtimes — upstream bytes tebako
does not compile); the wire is identical, and the launcher ABI never
learns which pattern a runtime uses.

## 1. Invocation surface

```
<runtime> --tebako-image <self|image-path>:<slot|->:<mount> ...
          [--tebako-trace <host-path>]
          --tebako-entry <argv0> <user args...>
```

- `--tebako-image` triples mount payloads BEFORE the interpreter
  starts: `<self>` = read the image from the running executable's own
  tpkg slot `<slot>`; `<image-path>` = read from a file. **Slot tokens:**
  a bare file (no trailer) mounts whole — slot `0` ≡ `-`; a packaged
  file mounts the numeric slot's trailer-described region, and `-` on a
  packaged file is a named error. A runtime-role slot
  (`format_id = TPKG_FORMAT_RUNTIME`) is never mounted. (The image-era
  `TEBAKO_RUNTIME_IMAGE` case is a bare path mounted whole — the `-`
  semantics without a triple.)
- **Mount order:** the env image first — on a runtime-on-runtime boot
  (spec 33) the OWNER's env image, immediately followed by the DEPENDING
  runtime's env image as the first triple — then payload triples in argv
  order; the table is longest-prefix and nested mounts are legal; any
  failure unmounts everything — never a partial mount. A triple's mount
  position may be the ROLE form `role+<name>` (spec 03 §2.8's runtime
  layout grants): the driver resolves it against the env image's declared
  `layout_grants` BEFORE the payload loop — the slice mounts at
  `<slices_at>/<slice-name>` (the slice names itself from its own image),
  the grant's `search_env` gains the mount (appended after inherited
  entries), an unknown role is the named `UnknownLayoutGrant` (exit 78),
  and a role form under an env image that grants nothing is the same
  error with an empty grant set. The role form never reaches the mount
  table unresolved. Any
  failure unmounts everything — never a partial mount. A mount whose
  ancestors exist in no mounted image MATERIALIZES them as synthesized
  read-only directories: `stat`/`readdir`/`realpath` walk the boundary
  (a `gem-home` slice's point dir enumerates its mounted children with
  plain `Dir`, and `Gem.paths=`'s component-wise realpath resolves each
  mounted home); a readdir at a boundary merges the image's own entries
  with the mounted-children names, the image's entry winning a name
  collision. The synthesis is read-path only — it writes nothing and
  changes no image.
- **The uniform VFS namespace (locked 2026-08-06):** declared mount
  points are POSIX absolute paths on every platform — in manifests, in
  trailer slot records, and on this wire. On windows the namespace
  presents on its own drive: the driver qualifies every declared mount
  `<mount>` onto the runtime root's drive (`<drive><mount>`) before any
  mount, union, or entry computation. The runtime root is a
  per-platform baked default owned by the runtime factory (ruby:
  `/__tfs__` on POSIX, `A:/t` on windows — short by owner decision,
  MAX_PATH headroom on every in-image path). An interpreter's C-level
  path expansion re-roots drive-relative paths (`/...`) onto the
  process cwd drive; only drive-qualified paths are stable across
  expansion, so qualifying is what keeps payload paths inside the VFS.
  The wire grammar therefore never carries a drive letter: `<mount>` is
  always the declared form, and a declared mount naming a drive is
  malformed. Lexical normalization inside the VFS treats a drive prefix
  as absoluteness itself: `A:/` is the drive ROOT — it normalizes to
  `A:/`, never to the relative-looking `A:` no mount holds (a collapse
  would drop the query off the dispatch table, and a sibling mount at
  `A:/t` would answer in the drive root's place).
- **Run-time root override (`TEBAKO_MOUNT_ROOT`, locked 2026-08-08):**
  the baked root is the default, never the only spelling. When
  `TEBAKO_MOUNT_ROOT` is set in the runtime's environment, the driver
  mounts the env image at that root instead and reports it from
  `tebako_mount_point` (the io-routing patches and the interpreter's
  rbconfig follow — era-2 rbconfig emits
  `ENV["TEBAKO_MOUNT_ROOT"] || <baked>`). The override is validated
  before any mount — an absolute path (`/…` or drive-qualified `X:/…`),
  no trailing slash, no `..` — a malformed value is exit 65 naming the
  variable. The override is then gated post-mount on the env image's
  layout grant (`mount_root_override: true`, layout schema_minor 1): an
  image without the grant predates the override era (its rbconfig is
  pinned to the baked root), so the driver refuses with exit 78 naming
  both the override and the image — never a boot whose load paths point
  at an unmounted root. Declared payload mounts qualify onto the
  override's drive exactly as they do the baked root's.
- **Mount modes (locked 2026-08-04):** every mount is `exclusive`
  (default) or `union`, declared per slot in the package manifest's
  `mounts:` block (spec 03 §6). An exclusive mount onto an occupied
  point is a named error (EEXIST). A union mount onto an occupied
  point merges the trees: directories combine, file conflicts resolve
  by the declared precedence (`after-env` — over the env image — or
  `after:<slot>`); union members are read-only and the union set
  (point + members + precedence) is journaled at boot. The driver
  reads the mode from the running package's OWN trailer (the `<self>`
  manifest block) — mount semantics never ride the argv grammar, so
  the launcher ABI is unchanged and drivers predating this section
  refuse a union package loudly (EEXIST), never silently. Payloads
  handed over without a package manifest (shim dispatch, bare images)
  are always exclusive.
- **Carried and shared payloads are indistinguishable on this wire**
  (spec 23 §13, additive 2026-08-25): a SHARED slice the loader resolved
  into the machine cache is handed over as an ordinary
  `<image-path>:-:<mount>` triple — a bare cache file, mounted whole; a
  CARRIED slice is the `<self>:<slot>:<mount>` form. Mount order,
  longest-prefix dispatch, union/exclusive modes, and
  unmount-all-on-failure apply identically — the driver neither knows
  nor cares where the bytes physically live. Resolution is loader-side
  (spec 05 §5): an unresolvable shared slice is the loader's named error
  BEFORE the handoff, never a driver case; and resolution follows the
  press-time lock (spec 23 §4) by locked digest, never fresh semver.
- `--tebako-entry` separates loader args from user args; `argv0` is the
  entrypoint inside the mounted tree, resolved against the FIRST
  `--tebako-image` mount (the app payload) — or against the runtime root
  when no image spec is given. On a runtime-on-runtime boot (spec 33)
  the FIRST triple is the depending runtime's env image: the entry
  resolves against the first triple whose mounted manifest is not that
  env image — with no payload triples, against the depending runtime's
  own mount (the self-boot smoke form) — and a bare NAME resolves
  against the DEPENDING runtime's `provides.entrypoints`, not the env
  image's. The driver verifies the entry's presence
  against the mounts the boot itself established (named error 65 when
  absent); an entry outside them belongs to the interpreter's own
  startup. A bare NAME (no `/`) is the keyword form. `self` is the
  reserved interpreter keyword: the boot starts the interpreter itself
  with the user's args and drops the keyword (the deploy shims' re-entry
  form). Any OTHER bare name (spec 30 §2's spawned-dependency dispatch)
  resolves against the ENV image's own `provides.entrypoints` (spec 03
  §2.2's runtime block): the declared `args_default` composes exactly as
  an app entry's would and the declared path is verified against the
  mounts THIS boot established; an undeclared name is the named error 65.
  With images but NO `--tebako-entry` at all, the boot mounts and starts
  the interpreter with its own args (the smoke form).
- `--tebako-trace <host-path>` (spec 25 §2, additive): arm the
  interception trace bus at boot, BEFORE any mount — the channel file is
  opened once and appended for the process's life. The `TEBAKO_TRACE`
  env names the same channel; the argument wins when both are set. A
  channel that cannot be opened is a loud stderr note and a disarmed
  bus, never a boot failure (spec 25 law 1: observability never gates).
  The consumed flag never reaches the interpreter's argv.
- The interpreter's own args are skipped (and `--tebako-extract` stays
  theirs); an unknown `--tebako-*` flag is a named error, never silently
  ignored.
- Everything before the first `--tebako-*` is the loader's; everything
  after `--tebako-entry` is the user's, verbatim. On success the driver
  replaces the process argv with
  `[<original argv0>, <args_default…>, <entry resolved in the VFS>, <user args…>]`
  — the entrypoint's declared `args_default` (spec 03 §2.2), read from
  the app payload's own manifest, composes between the interpreter and
  the entry, and the program name stays at index 0 so the interpreter
  parses its argv conventionally and takes the entry as its script.
  args_default has ONE owner (tebako#503, 2026-08-31): the runtime side
  — this rewrite, linked and wrapper patterns alike (spec 29 §1).
  Loaders (the shim's dispatch, the bootstrap's handoff) never carry
  it; a zero-runtime entrypoint (no driver exists) is the exception —
  there the shim appends them as the program's leading args.

## 1a. The `wasm32-wasi` host form (the preopen contract, tebako#1309)

A `wasm32-wasi` runtime (spec 03 §3's axis entry) is physically two
artifacts like every runtime pair — a portable wasm interpreter module
and its environment image — but it serves every wasm host from ONE
pair. Its loader is a native **host shim** (the wasm bootstrap form):

- It resolves the runtime pair from the store (the same resolution, store
  layout, and trust machinery as a native boot — nothing forks).
- It preopens, in a wasm preview1 capability sense, the runtime env
  image's directory and each payload image's directory, so the guest can
  name the image files without any extraction.
- It instantiates the module with the **spec-17 driver contract
  unchanged** (§1): the guest argv carries
  `--tebako-image <guest-image-path>:<slot|->:<mount>` triples in payload
  order followed by `--tebako-entry <argv0> <user args…>`, and the guest
  env carries `TEBAKO_RUNTIME_IMAGE=<guest-env-image-path>`. The driver
  inside the wasm interpreter mounts the images through the same TFS
  mount fabric as a native boot.

**The guest namespace (locked):** the env image's host directory is
preopened at `/tebako/env`, so the guest env image is
`/tebako/env/<image-file-name>`; payload `i`'s host directory (its index
in argv order) is preopened at `/tebako/payload/<i>`, so its guest image
is `/tebako/payload/<i>/<image-file-name>`. The preopen is the only path
by which image bytes reach the guest: the image is mounted — never
extracted — and no extract path exists. The plan for these paths is
owned by `crates/tebako-wasm` (`tebako_wasm::plan_boot`); the host shim's
wasm-engine binding consumes it and does not re-derive the grammar. A
non-absolute host path, a missing/non-UTF-8 file name, a mount point that
is not POSIX-absolute, or an empty argv0 is a named plan failure (exit
65 class), never a guessed spelling.

**Install-time compile.** The artifact that ships is the portable `.wasm`
module; each host compiles it once and keeps the compiled form in the
host's module cache, so steady-state startup is the warm number rather
than the cold compile of the module. An AOT precompiled artifact is an
optional install-time product of the same module (keyed by host triple
and engine version), never a second required runtime artifact.

**The AOT module cache (tebako#1457).** Besides wasmtime's internal
cache, the host drives the store's own AOT cache, owned by
`tebako_wasm::aot` (`crates/tebako-wasm`). An entry is keyed by three
derived values and nothing else:

- the **module digest** — the sha256 of the module file's bytes (the
  content address: a different module can never load another module's
  compiled code);
- the **engine version** — the resolved wasmtime version
  (`tebako_wasm::ENGINE_VERSION`, flowed from cargo's `Cargo.lock` by
  the crate's `build.rs` — the one owner of the value; an AOT artifact
  deserializes only under the release that produced it);
- the **host** — the release-asset spelling of `tpkg::Platform::host()`
  (spec 03 §3's single platform-spelling owner, e.g. `macos-arm64`).

Layout under the machine store (spec 05 §3):

```
wasm-aot/<host>/<engine-version>/<module-digest>.cwasm          # 0444
wasm-aot/<host>/<engine-version>/<module-digest>.cwasm.sha256   # trust anchor ("<sha>  <file>\n")
wasm-aot/<host>/<engine-version>/<module-digest>.cwasm.origin   # provenance marker (engine, version, host, module digest)
```

The store rules are the native store's (spec 05 §3): a writer-unique
staging file in the entry's own directory renamed into place, the entry
made read-only, then the `.sha256` anchor (its rename is the commit
point) and the `.origin` marker. A present, anchor-verified entry is a
**hit** — the host deserializes it and compiles nothing. A missing entry
is a plain **miss** — the host compiles the module and stores the
artifact for the next start. An entry present without its anchor, an
anchor that does not parse, and an entry whose bytes hash differently
from its anchor are **named refusals** (`tebako_wasm::AotError`:
`MissingAnchor`, `MalformedAnchor`, `Tampered`): the host refuses to
boot rather than recompiling over a tampered entry — the operator
removes the entry (`tebako_wasm::aot::remove`) to recompile. A failure
to WRITE the entry after compiling is recorded as
`AotReport::CompiledStoreFailed` while the boot proceeds on the
just-compiled module (a startup-cost product, never a capability); the
load outcome is observable through `WasmtimeHost::aot_report` (`Hit` /
`CompiledAndStored` / `CompiledStoreFailed`).
`tebako_wasm::shim::run` drives the cache under the request's store home
(`$TEBAKO_HOME/wasm-aot/…`).

**The AOT operator surface.** `crates/tebako-wasm`'s `tebako-wasm-aot`
binary is the cache's operator surface (tooling: never staged into a
release and never linked into the size-gated bootstrap). `path <module>`
prints the derived entry path, `check <module>` validates the entry (exit
0 hit / 1 miss / 70 refused by the trust anchor), `precompile <module>`
compiles and stores an entry (idempotent on a verified hit; refuses a
tampered one), and `bench <module>` measures the cold compile against
the warm anchor-verified load (`compile_ms`, `load_ms`, `speedup`).
Exit codes: 0 success, 1 miss, 64 usage, 65 unreadable module or key
refusal, 69 the engine is not linked in this build (`precompile`/`bench`
without the `wasmtime` cargo feature — `path` and `check` still work),
70 the trust-anchor refusal (tampered, unanchored or malformed anchor).


**LimniFS-only under WASI.** The C-backed format backends (dwarfs-t,
squashfs-tools-ng) and the ENC transform's vendored crypto do not build
for `wasm32-wasip1`: the tfs crate compiles with `backend-limnifs` only
(zip/tar, pure Rust, may ride), enabling a C-backed or `enc` feature is a
named compile error, and a mount of a compiled-out format answers the
named `ENOTSUP` (spec 20 §5). `TEBAKO_MOUNT_RW` and a lazy range mount
answer the same named `ENOTSUP`.

**Open-flag translation at the VFS boundary.** wasi-libc renumbers the
`open(2)` flag word: `O_RDONLY` is `0x04000000` (not zero), `O_ACCMODE`
is `0x1e000000`, `O_NOFOLLOW` is `0x01000000`. The VFS reads an access
mode and the no-follow bit only through an explicit, ABI-parameterized
translation (`crates/tfs/src/open_flags.rs`), never by comparing raw
bits against the target's libc constants or treating literal zero as
"read": under WASI zero is not `O_RDONLY`, so a write proposal is
classified as write-capable and fails on a read-only mount with `EROFS`.

**The press surface (`tebako press --platform <triplet>`).** A press
targets the host platform by default; `--platform` selects an axis entry
(spec 03 §3), by its vcpkg-form triplet or the release-asset spelling
(`wasm32-wasi` / `wasi-wasm32`), and `wasm32-wasi` is the one cross-target
platform — one portable artifact serves every wasm host. The chosen
platform is the single value every resolver reads (the bootstrap, the
runtime pair, the pair-entry name, the composition and spawn lookups), the
recipe's `platforms:` leg (`platforms: - wasm32-wasi`, and a recipe naming
one leg is that target; several legs require `--platform`, a named refusal
otherwise), and the pressed app payload's L1 `platforms:` coverage
(spec 03 §3): a host press records `universal`, a `wasm32-wasi` press
records `[wasm32-wasi]`. Every unsupported combination is a named refusal
before any heavy work: a native target other than the host (the press
executes the native pair on the press host), a C-backed `--format` for
wasm (LimniFS-only), a self-contained (`--mode self-contained` /
`--embed=all`) wasm press (the host shim resolves the pair from the
store), a Gemfile project for wasm (the Gemfile deploy runs bundler
through the runtime pair), and a `--suite` press for a non-host target.
A wasm payload is portable: it mounts at the POSIX runtime root
`/__tfs__` and carries no host executable suffix, whichever host runs the
press.

**Boundaries (preview1):** no sockets (`net/http` out), no threads
(`Timeout` out), no process spawn, and no load-time native-extension
linking — the pure-language lane only (factory-time static linking is
the recorded widening shape). The driver contract version is unchanged
(§6: contract 2); the wasm runtime declares the same contract fields.

**The driver compiled for `wasm32-wasip1`.** `tebako-driver` is linked
into the wasm interpreter build and compiles for `wasm32-wasip1` in a
preview1-scoped form: tfs is `backend-limnifs` only (no
`backend-remote`), and the dependency closure carries no HTTP/TLS stack
(no `tebako-http`, no `rustls-native-certs`). Each driver path that
preview1 cannot provide is compiled out and answers a NAMED refusal
(`ENOTSUP` in the message, the driver's own exit class) — never a
compile failure and never a silent degradation:

- **lazy range mount** — the LAZY_SEEDING state machine still classifies
  (torn descriptor = 65), but the range mount and its HTTP transport are
  absent; opening a seeded entry is the named `ENOTSUP`, exit 69 (spec 39
  §2's compiled-out rule). The seal thread is never spawned (no threads).
- **trust bridge** — no OS trust store enumeration, no extra-`ca`/store
  PEM merge: a conveyed `TEBAKO_TLS_PLATFORM_ROOTS` / `TEBAKO_EXTRA_CA`
  or a non-empty operator CA store is the named `ENOTSUP`, exit 65
  (the bare materialized cert still exports when no merge is asked).
- **bounded consumption** (`resources:`) — no `setrlimit`, no `fork`, no
  watchdog thread: a boot declaring bounds is the named `ENOTSUP`,
  exit 73.
- **materialize tree lock** — no file lock in preview1; the windows-only
  tier's lock is the named `ENOTSUP`, exit 69.
- **spawn planning** — an exposed command edge that would need a child
  process is the named `ENOTSUP` (the FFI's error string), never a
  fall-through to a host binary; a payload with no spawn edge is
  unaffected.
- **preload shim** — a declared `preload_shim` (native interposition) is
  the named `ENOTSUP`, exit 78 (preview1 has no dynamic loader).
- **kernel hardening** — the existing unsupported-platform refusal
  (exit 73), unchanged.

Everything else compiles and runs unchanged: the mount fabric
(LimniFS-only), the jail policy, open-flag translation, materialization
extraction, the entry handoff and argv rewrite. The native builds are
behaviourally byte-identical. `ci/wasi-tfs-compile.sh` compiles the
driver for `wasm32-wasip1` on the smoke row so the scoped build cannot
rot.

**The host shim's engine binding.** The pure plan and the engine
binding live in `crates/tebako-wasm`:
`tebako_wasm::store::resolve_wasm_pair` resolves the newest compatible
`wasi-wasm32` runtime pair cache-only from the machine store through
`tpkg::runtime_store::scan_cached_for_platform` (the store grammar's one
owner — the host platform's entries are invisible to it, and a pair
without its verified `.tfs` + `.sha256` env image is a named refusal);
`tebako_wasm::shim` turns a request into the complete `WasmBootPlan` and
runs it; `tebako_wasm::wasmtime_host::WasmtimeHost` implements the
`WasmHost` seam over wasmtime's preview1 (`p1`) surface — read-only
preopens (`FsPerms::ReadOnly`), no inherited host env or network
capability, the plan's argv/env verbatim, `proc_exit` mapped to the
guest exit code, and the engine's module cache enabled best-effort
(§1a's install-time compile).

The engine is an OPTIONAL cargo feature of the crate (`wasmtime`), OFF
by default: no shipped tool links wasmtime, so the size-gated bootstrap
and every current artifact stay byte-identical. The pinned engine is
wasmtime / wasmtime-wasi `48.0.12` — the newest patched release of the
48 line, whose declared `rust-version` is `1.95.0` (48.0.7 is the first
release clearing GHSA-mghf-wjfp-p5xm; 49+ require 1.96). The CI
toolchain pins Rust 1.95; the workspace `rust-version` floor stays
`1.88`, and the `wasmtime` feature is the only 1.95 consumer — the
resolver fallback in `.cargo/config.toml` keeps every default build on
1.88-compatible dependency patches, and no shipped artifact turns the
feature on. Without the feature,
`tebako_wasm::shim::run` does not fail and does not drop the plan: it
returns the named `ShimOutcome::EngineNotLinked` carrying the fully
built plan. `ci/wasi-tfs-compile.sh` runs the crate's tests with the
feature enabled so the binding stays green.

**The `wasi-wasm32` bootstrap release asset (tebako#1466).** The press's
bootstrap resolution (spec 19 §4) runs against the target's
release-asset spelling: a `tebako press --platform wasm32-wasi` asks the
product release for `tebako-bootstrap-<version>-wasi-wasm32` (the
`wasi-wasm32` spelling of the spec 03 §3 axis entry) and its
`<asset>.sha256` sidecar. The asset is the **portable bootstrap
module** — the `wasm32-wasip1` module built from
`crates/tebako-wasm-bootstrap` — one artifact serving every wasm host,
exactly as the runtime module does; a per-host native host shim is a
separate host artifact and is not this asset. The module embeds the
bootstrap's `artifact-info` card (spec 18 §2.2, spec 19 §7: schema
`artifact-info` 1, artifact `tebako-bootstrap`, era 2, launcher ABI 1,
contract version 2) through the card grammar's single owner
(`crates/tebako-artifact-info`), so `tebako inspect` and a press read it
from the bytes unchanged. Preview1 has no process spawn: the module's
entry answers `--version` / `--help`, `--contract` (the embedded card)
and otherwise the named manifest refusal (exit 65 — a bare module has
no package to read, and the native host shim owns the §1 handoff). The
release pipeline builds it on a `wasi-wasm32` leg under the bootstrap's
size gate (< 3 MB), gates the staged bytes on wasm magic + the card,
and publishes it with the same sidecar, signature arms, SBOM and
completeness accounting as every other platform's bootstrap. A release
carrying no `wasi-wasm32` bootstrap asset is the named 141 refusal (no
usable bootstrap index for the wasm spelling) — never a fallback to the
host platform's bootstrap.

## 2. Environment

| var | meaning |
|-----|---------|
| `TEBAKO_RUNTIME_IMAGE` | image-era: absolute path of the runtime's own `.tfs` (driver mounts it instead of any embedded image) |
| `TEBAKO_PACKAGE_PATH` | spec 17 §2.4 (tebako#1303): the absolute canonical path of the pressed package executable the user launched — derived by the driver from the first slot-backed package image in the handoff (`<package-path>:<slot>:<mount>` or an own-slot `self:<slot>:…`), symlinks resolved to the real file, ordinary drive or UNC spelling on windows (never a `\\?\` verbatim path). Set for pressed-package boots (self-contained and lean packages); empty for managed `tebako run`/shim dispatch, bare-image and standalone runtime boots (never the shared runtime executable). The value is not read from the inherited environment; it survives this boot's credential scrub, is inherited by child processes, and a nested package boot overrides it with the inner package path. |
| `TEBAKO_SPAWN_LOCK` | spec 30 §2: the dispatcher's spawn-time pins for the payload's `kind: runtime` edges — `engine=language_version:tebako_version`, `;`-joined in manifest order. The driver consumes it at spawn (cache-only resolution to the pinned pair) and never propagates it to a spawned child |
| `TEBAKO_TFS_MOUNTS` | `image[:slot]:mount,…` — mounts to establish (preload-shim path); grammar in §2.1 |
| `TEBAKO_MOUNT` | data-payload mount grant (tebako#1454): `<slice>:<guest-path>[:ro]` — the same grammar, parser and mount table as `TEBAKO_TFS_MOUNTS` (§2.1), consumed by the preload shim for ANY process (no tebako runtime required). `:ro` is the only access (mounted images are read-only); `:rw` is the named EX_CONFIG refusal (78) at preload init. The declaration IS the grant — the launcher exports it, the child-env contract re-asserts it, and an undeclared guest path stays an ordinary host path (ENOENT under `open`, EACCES under `deny`) |
| `TEBAKO_JAIL` | jail policy env form (spec 08) — the driver/preload enforces it |
| `TEBAKO_JAIL_SOURCE` | audit label of the policy's origin (`manifest` / `user` / `manifest+user`, or the exporting surface) — journaled with every denial (spec 08 §2) |
| `TEBAKO_JAIL_JOURNAL` | explicit audit-journal path (default: `$TEBAKO_HOME/journal.log`) |
| `TEBAKO_AIRGAP` | spec 08 §2.4 (tebako#1397): the enforced air-gap mode (`1` = on). The driver parses it, refuses a malformed value or a `net:` conflict with exit 73, synthesizes `open;airgap` when no `TEBAKO_JAIL` was handed, and exports both `TEBAKO_AIRGAP=1` and the effective spec to the interpreter/preload |
| `TEBAKO_HARDENED` | spec 08 §2.3: the kernel-hardened tier's internal inheritance marker — the driver exports `kernel` after the kernel arm armed; the preload constructor requires it to admit a hardened spec, and the interposed exec family re-asserts it; stripped on a nested package boot |
| `TEBAKO_TRACE` | spec 25 §2: the interception trace bus's channel file (JSONL). Opened at boot before any mount, appended for the process's life, never policy-gated; children re-derive it from the inherited env. `--tebako-trace` wins when both are set. With `TEBAKO_TRACE_TIMING` truthy at arm time the bus also emits the boot-waterfall `phase` events + counter snapshots (spec 25 §9) |
| `TEBAKO_TRACE_TIMING` | spec 25 §9 (tebako#1446): the boot-waterfall timing switch — truthy arms the `phase` event emitter and the counter snapshots; absent/false keeps the capture byte-identical to the untimed stream. Set by `tebako trace run --timing`; kept through the credential scrub so children re-derive timing |
| `TEBAKO_TRACE_NO_PRELOAD` | spec 25 §9.5 (tebako#1446): the shim on/off differential's diagnostic switch — truthy makes the injection export skip the preload pair (no shim materialization, no `LD_PRELOAD`/`DYLD_INSERT_LIBRARIES`, no `TEBAKO_PRELOAD_SHIM`). Profiling-only; a payload that needs the interposition loses it |
| `TEBAKO_EXEC_CACHE` | spec 22 §6: the boot's exec-cache root — materialized binaries/libraries live under it (per-process on POSIX; leave-in-place and content-keyed on windows, spec 22 §2.1); read-only to payloads |
| `TEBAKO_NO_LOAD_TIER` | spec 22 §6 (operator-set, launch-time): `1` (any non-empty, non-`0` value) disarms the native-extension load tier and forces the baseline copy delivery — Linux's memfd `dlopen`, macOS's `clonefile` from the content-addressed blob store. Never exported by the driver; unset, empty or `0` leaves the tier armed |
| `TEBAKO_RUNTIME_DLL` | spec 22 §2.1 (windows only): the runtime's own PE module basename (e.g. `x64-ucrt-ruby340.dll`), flowed from the factory record — the single owner — and exported by the driver at boot. The tfs PE closure walk excludes a bare import name matching it (case-insensitive, bare names only); POSIX legs never read it |
| `TEBAKO_PRELOAD_SHIM` | spec 22 §3: the preload shim's in-VFS path, flowed from the env image's `preload_shim` layout grant — the interpreter's spawn hook reads it (never a hand-written copy); the driver additionally arms `LD_PRELOAD` (ELF) / `DYLD_INSERT_LIBRARIES` (macOS) with the materialized host copy |
| `TEBAKO_MOUNT_<SLUG>` | spec 22 §6 + v2-1/20: per co-mounted payload image, its physical mount point (drive-qualified on windows). SLUG is the mount's mechanical uppercase form: `/tools/inkscape` → `TEBAKO_MOUNT_TOOLS_INKSCAPE`; two mounts slugging alike is a named boot error (65). The root mount `/` exports nothing — `TEBAKO_MOUNT_ROOT` stays the mount-root override (§1). Under the §7 materialize tier the value is the extracted HOST dir, never the VFS point |
| `TEBAKO_MATERIALIZE_BOOT` | spec 17 §7 (windows only): the materialize tier's respawn marker, exported together with the rewired `TEBAKO_MOUNT_ROOT`; a boot finding it scrubs both before §1's override is read and re-derives the tier from the env image's grant |
| `TEBAKO_JIT_DEFAULT` | spec 17 §2.2a: `zjit` / `yjit` when the loader supplied the default JIT env var; kept through the driver's credential scrub so a nested package boot distinguishes a loader default from an explicit user setting |
| `TEBAKO_PREFETCH_CONCURRENCY` | spec 39 §4.1 (tebako#1438): the lazy env image's boot-set burst's in-flight range-request bound — an integer `1..=16` (absent = 4). The driver reads it at the lazy mount-open; an unparseable value or one outside the range is the named 65, never a silent clamp. Cache-only (`TEBAKO_OFFLINE=1`) and sealed opens fetch nothing, so the knob is inert there |

| `PATH` | spec 22 §3.2: led by the launcher dir (`<exec-cache-leaf>/wrap-bin/`) when the env image delivers the preload shim — every declared dependency executable materialized as a self-injecting wrapper (unix; the SIP-strip answer) — then every co-mounted DEPENDENCY image's declared bin dirs (the dirname of each `provides.entrypoints[].path` / `provides.executables[].path` in the image's own `/__tpkg__/manifest.yaml`, joined under its mount, in triple order). The first triple (the app payload) never contributes; an image without a readable manifest declares no bins; a corrupt manifest or an unmaterializable declared executable is a named 65. On windows the boot-materialized library-alias directories complete the same lead (spec 22 §2.1's bare-name rule) — every co-mounted image contributing, the env image and the app payload included; the lead order is locked: launcher dir → dependency bin dirs → alias dirs → the inherited `PATH`. Under the §7 materialize tier the dependency bin dirs name the extracted HOST trees (`<trees>/<key>/<bin>` — the same mount→host map the `TEBAKO_MOUNT_<SLUG>` export consumes), never the VFS points: the host loader's `PATH` search cannot resolve the VFS spelling |
| `SSL_CERT_FILE` | spec 22 §4 (the cert convention's env surface — driver-owned, the driver being the single owner of the materialized host path): when a mounted image declares a `materialize:` entry ending `ssl/cert.pem`, the driver exports the cert's materialized HOST path at boot, in both boot shapes. An unset/empty value is set; a value lexically under the effective runtime mount root (a stale in-VFS spelling — `A:/t/ssl/cert.pem` — resolved by the patched IO but unreadable by libcrypto's native CRT IO) is rewritten; a real host path is the user's own configuration and always wins. No declared cert → nothing is set (the POSIX no-op) UNLESS the operator CA store is non-empty (tebako#541, spec 22 §4 Rule R4): then the bundle is the enumerated platform store plus the store PEMs under the exec cache's `resources/store-trust/` namespace, and this var names it. When the trust bridge (§2.3) is in force the exported path names the MERGED bundle, content-keyed by the merge inputs |

### 2.1 The `TEBAKO_TFS_MOUNTS` grammar (the preload re-mount wire form)

```
mounts     = entry *( "," entry )
entry      = image-ref ":" mount [ ":" access ]
image-ref  = image-path [ ":" slot ]
image-path = absolute host path (may itself contain colons)
slot       = 1*DIGIT / "-"
mount      = "/" *path-char              ; a VFS-absolute mount point
access     = "ro"                        ; the only access — "rw" is a named error
```

- **Parse from the right.** Per entry: the mount is the field after the
  last `:` (it MUST start with `/`); the slot is recognized ONLY when the
  remainder's rightmost field is all digits or exactly `-` — then the
  image path is what is left. Anything else after a colon stays part of
  the image path: host paths may contain colons, and the grammar never
  rejects them.
- **Slot meaning.** Absent ≡ `-` ≡ the whole file (a bare image — the
  pre-slot behavior, unchanged). A numeric slot names a package slot: the
  consumer resolves slot → byte region against the file's tpkg trailer
  (spec 04). On a trailer-less file a numeric slot is a named error; a
  slot out of range is a named error; a runtime-role slot
  (`format_id == 4`) is never mounted — a named error.
- **Windows.** Right-parsing keeps drive colons intact:
  `C:\pkg.tebako:0:/__tfs__` is package `C:\pkg.tebako`, slot 0, mount
  `/__tfs__`; `C:\image.tfs:/data` is the bare image `C:\image.tfs`,
  whole file, mount `/data`.
- **No `<self>`.** The CLI triple form's `<self>` token (§1) is NOT
  meaningful in the env form — the consuming process is a different
  executable from the one that was stitched. The emit side always spells
  the package's absolute host path.
- **The optional access field (tebako#1454).** `image[:slot]:mount[:ro]`
  — the data-payload spelling. `ro` is recognized only as an exact
  rightmost field (a mount point is absolute, so `/ro` is a mount point,
  never the access); it parses to the same declaration and restates the
  invariant (mounted images are read-only by construction — spec 11 §7,
  spec 24 §5). `rw` is a named refusal (`access 'rw' … is not supported —
  mounted images are read-only`), never a silent downgrade. The CLI form
  `image[:mount][:ro]` (the `tfs exec` / `tebako exec --mount` spelling)
  follows the same rule.
- **The data-mount env (`TEBAKO_MOUNT`).** The preload shim consumes
  `TEBAKO_MOUNT` through the SAME parser and mount table as
  `TEBAKO_TFS_MOUNTS`; the two variables compose (TFS mounts first, then
  data mounts; a repeated mount point is a union member in both). An
  error message names the variable that carried the offending token
  (`TEBAKO_MOUNT: …` / `TEBAKO_TFS_MOUNTS: …`), and either variable's
  malformed value is EX_CONFIG (78) at preload init. A data declaration
  is state-detected exactly like an env-image declaration (spec 39 §9):
  a present file mounts whole, an absent file with a valid `.lazy.json`
  descriptor beside it mounts the caching range source — lazy reads hold
  for data slices too.
- **Emit rule.** A mount established from a whole bare image serializes
  as `image:mount`; a mount established from a package slot serializes as
  `image:slot:mount`. `:ro` is never re-spelled (like the `-` slot) —
  the canonical form omits it. Consumers re-exporting their mount table to a
  spawned child MUST preserve the slot form, so the child mounts the same
  region — never the whole package file (mounting a packaged file whole
  sniffs the trailer and fails; spec 22's spawn re-entry is the victim).
- **Union serialization.** A union mount (§1's `mode: union`) serializes
  as MULTIPLE entries at the same mount point: the incumbent first, then
  each member in shadow order (the order they were unioned on). A
  consumer that can union (the preload shim) MUST treat a repeated mount
  point as a union member — layered over the earlier declaration with
  this spec's §1 semantics — never as a duplicate-point error. A
  consumer that cannot union MUST fail closed with a named error.
  Serializing only the incumbent is a wire bug: the child boots with
  half the tree (the packed-mn POSIX failure — the app payload unioned
  over the env image at the runtime root never reached spawned
  children).

### 2.2 Interpreter-option env (`interp_env`, IMPLEMENTED 2026-10-07 — tebako#559)

The spec 07 §9.1 chain's product is ordinary process env, not a driver
wire var: the dispatcher (the shim in managed mode, the bootstrap in
standalone) computes the effective interpreter-option map and exports
each winning key BEFORE the exec/handoff, so the interpreter's own
option processing reads it at boot (`RUBY_YJIT_ENABLE`, `PYTHON_JIT`,
`JAVA_TOOL_OPTIONS`, …). Consequences on this contract:

- **The driver applies nothing and never touches these vars.** They are
  not `TEBAKO_*` control vars, not in the M7 scrub list, and not
  rewritten by any boot pass — a value the driver finds set is the
  chain's outcome by construction.
- **Boot order is safe by construction:** the driver's boot exports
  (the §2 table's own vars) and the materialization passes all run
  before the interpreter initializes, and none of them name an
  interp_env key (the manifest grammar forbids `TEBAKO_*` there — spec
  03 §2.7).
- **Spawned children (specs 30/32)** inherit the parent process's
  environ, so a spawned entrypoint sees the parent's effective map. A
  spawned PROVIDER's own L1 `interp_env` does NOT apply on that path in
  this phase (the driver merges nothing) — that axis is a later
  amendment; a payload needing it is dispatched through the shim, which
  runs the full §9.1 chain.
- The auditability requirement is served at dispatch: the effective map
  and each key's provenance layer render through the spec 15 §4
  surface; no per-run journal entry exists in this phase.

### 2.2a Default interpreter JIT policy (loader handoff, IMPLEMENTED 2026-12-26; capability-driven 2026-12-28, tebako#1347)

The loaders — the bootstrap in standalone mode and the shim in managed
mode — switch the runtime line's JIT on by default at handoff, because
tebako runtimes compile the JIT in while upstream leaves it runtime-off.
**The runtime release-index entry's additive `capabilities` array (spec
13 §2a) is the authority when the manifest declares it:**

| declared capability | default | handoff env |
|---|---|---|
| `zjit` | ZJIT | `RUBY_ZJIT_ENABLE=1` |
| `yjit` (and no `zjit`) | YJIT | `RUBY_YJIT_ENABLE=1` |
| `jit` only, or no JIT capability | none | — |

- **The declaration is the authority; the loader never picks a JIT the
  runtime did not declare.** A runtime declaring both `zjit` and `yjit`
  takes ZJIT. `jit` names the generic engine JIT switch and selects no
  loader default. The factory declares capabilities per platform entry,
  so the loader applies no host filter to a declared entry.
- **Unknown capability strings are ignored with a named diagnostic**
  (`unknown runtime capability "<raw>" ignored (known vocabulary: …)`):
  never a hard failure, never a guess. A present but torn `capabilities`
  value (not an array, or a non-string member) declares nothing and
  raises the same named diagnostic — the loader does not fall back to
  the heuristic when the manifest spoke.
- **Legacy manifests (no `capabilities` field).** Absent keeps the
  shipped version heuristic, byte-for-byte:

| runtime language version | default | handoff env |
|---|---|---|
| ruby >= 4.1 | ZJIT | `RUBY_ZJIT_ENABLE=1` |
| ruby >= 3.1, < 4.1 | YJIT | `RUBY_YJIT_ENABLE=1` |
| ruby < 3.1, other engines, windows | none | — |

- **Explicit choices always win.** Either JIT variable present in the
  inherited environment (any value: the target variable's falsey value —
  anything except Ruby's `1`/`true`/`yes` — disables the default; the
  other variable's truthy value selects that JIT), any JIT option in
  `RUBYOPT` or in the visible leading interpreter arguments (`--yjit*`,
  `--zjit*`, `--jit`, `--disable=…jit|all`, `--enable=…jit|all`), or a
  payload/config `interp_env` declaration of either variable suppresses
  the default — whether the default came from capabilities or from the
  legacy heuristic. The loaders skip the default when they see such a
  choice; an explicit CLI/RUBYOPT option keeps Ruby's own precedence over
  any env var.
- **Nested boots.** A loader-supplied default carries
  `TEBAKO_JIT_DEFAULT=<zjit|yjit>`; the driver keeps the marker through
  its credential scrub (it is a contract variable). A nested package
  boot treats the marker plus the matching `=1` as an inherited default
  (not an explicit user setting), neutralises it, and applies its own
  line's default. An empty marker clears an inherited marker.
- **Opt-out for packaged apps**: `RUBY_ZJIT_ENABLE=0` (ZJIT default) /
  `RUBY_YJIT_ENABLE=0` (YJIT default), or `RUBYOPT=--disable=jit` (or
  `--disable=zjit` / `--disable=yjit`); `tebako run ruby --disable=jit …`
  for the engine surface.
- **Scope**: launcher-side policy only — the driver sets no JIT variable
  (§2.2's first bullet stands). A runtime invoked with no loader (direct
  exe invocation) keeps upstream's off-by-default behaviour until an
  explicit env or argument enables the JIT.
- **Query surface.** `tebako runtime capabilities <engine> [--json]`
  (offline: reads the cached runtime entry's release-index mirror)
  reports each cached line's declared capabilities, ignored strings and
  named diagnostics, and the derived default JIT; `--json` is the
  `runtime_capabilities_schema: 1` document (`runtimes[]` rows with
  `capabilities`, `capabilities_declared`, `ignored_capabilities`,
  `diagnostics`, `jit_policy`, `jit_policy_source`, `jit_env`).
  `tebako inspect <runtime-dir>` (and `--contract`) carries the same
  `capabilities` array on its contract card (spec 15 §4).
  Factories' emission of `capabilities` is the follow-up; the product
  accepts both legacy and capability-declaring manifests (above).

### 2.2b Precompiled interpreter state defaults (product-side contract SHIPPED, factory emission PLANNED; tebako#1439)

Most of a runtime line's first response is the interpreter's own boot —
a cold compile or parse of code that is deterministic from the pins.
The runtime factory precomputes that work at factory time and ships it
inside the env image (Python `.pyc` bytecode, a Java AppCDS archive, a
Node V8 startup snapshot / compile cache, a Ruby load-path index, a
.NET ReadyToRun composite). The runtime release-index entry declares
what its env image carries through the additive `precompiled` block
(spec 13 §2a; `docs/spec/schemas/runtime-manifest.yaml` MINOR 6; the
per-engine factory recipes are the contract in
`docs/precompiled-interpreter-state.md`):

```yaml
precompiled:
  reproducible: true                 # required; false is refused by name
  source_date_epoch: 1767225600      # optional: the pinned epoch
  assets:
    - kind: java-cds                 # python-pyc | java-cds | node-v8cache |
                                     #   ruby-index | dotnet-r2r
      path: /lib/tebako/precompiled/app.jsa   # in-image POSIX-absolute
      sha256: <64 lowercase hex>
      size_bytes: 123456             # optional
      flag: "-XX:SharedArchiveFile=" # optional interpreter default
```

- **Absent = not precompiled.** A legacy or non-precompiled card carries
  no block; the interpreter boots cold exactly as today (the additive
  rule).
- **One vocabulary, one owner.** `kind` is one of `python-pyc`,
  `java-cds`, `node-v8cache`, `ruby-index`, `dotnet-r2r`. Unknown kinds
  are future vocabulary: ignored with a named diagnostic, never an
  error. A duplicate `kind` is refused by name — one archive per engine
  family. `path` is the archive's in-image path (the uniform VFS
  namespace, §1).
- **A default, never a lock.** The runtime factory composes the declared
  `flag` (e.g. `-XX:SharedArchiveFile=`) into the runtime's own env
  defaults; the loader adds NO layer and injects nothing (§2.2's first
  bullet stands), so the §2.2 / §2.2a precedence is unchanged: a
  payload's `interp_env` declaration of the engine's option variable, an
  operator config/env value, or an explicit interpreter flag in the
  visible leading argv always wins. A payload that overrides interpreter
  flags still runs correctly; no product gate reads the block.
- **A stale or mismatched archive is IGNORED BY NAME.** When the
  archive's build lineage disagrees with the running interpreter (engine
  or ABI version drift — a compressed-oops, class-layout or
  bytecode-magic change), the runtime ignores the archive and boots
  cold, emitting a named one-line diagnostic that names the archive path
  and the kind. Never a refusal, never a boot failure: the archive is an
  optimization, and the env image's own `.sha256` stays the fetch-time
  trust anchor (spec 05 §4 — verification at fetch/install, never per
  run).
- **Determinism is the factory's gate.** `reproducible: true` is
  required; the archives carry no timestamps and no random material, the
  factory pins `SOURCE_DATE_EPOCH` (declared as `source_date_epoch` when
  useful) and gates on twin-run byte-identical archives (spec 52's
  reproducibility block carries the same epoch pin for the image
  itself). `reproducible: false` is refused by name at read: an archive
  whose bytes are not reproducible is stale by construction.
- **A torn block is refused by name at read.** Not a map; a missing or
  non-bool `reproducible`; `assets` missing, empty or not a list; an
  asset without a usable `kind`, `path` or `sha256`; a bad
  `size_bytes`/`flag`/`source_date_epoch`; a duplicate `kind` — each is
  a named error naming the entry and the offending field, and the block
  declares nothing (never a silent drop). The runtime card itself is
  NOT refused: the block is advisory, so the pre-download gate's verdict
  is unchanged and `tebako inspect <runtime-dir>` prints the named
  refusal on its `precompiled:` line.
- **Query surfaces (additive fields).** `tebako runtime capabilities
  <engine> [--json]` rows add `precompiled_declared`, `precompiled`
  (array of `{kind, path, sha256[, size_bytes][, flag]}`),
  `precompiled_source_date_epoch`, `ignored_precompiled_kinds`,
  `precompiled_diagnostics`, `precompiled_error`; `tebako info runtimes
  [--json]` carries the same fields; `tebako inspect <runtime-dir>
  [--json]` carries them on the contract card (spec 15 §4).
- **Remaining acceptance (PLANNED).** Factory emission of the block and
  the archives is the runtime factories' work — the recipes are
  `docs/precompiled-interpreter-state.md`; the per-runtime
  `first-response.cold.median.<engine>` rows in
  `benchmarks/covenant.yaml` are PLANNED rows (spec 27 §11.1) until the
  factory bench legs measure them. The product accepts both legacy cards
  and precompiled-declaring ones today.

### 2.3 The trust bridge (roadmap 81, IMPLEMENTED 2026-09-12)

The loader plane's network configuration (spec 04's `network:` grammar —
the single resolution owner) already trusts the enterprise proxy story
for its OWN fetches: `tls_roots: platform` / `TEBAKO_TLS_PLATFORM_ROOTS`
(the OS store, where the GPO/MDM-pushed proxy CA lives) and additive
`extra_ca:` / `TEBAKO_EXTRA_CA` (org PEMs parsed into the bundled
roots). This subsection is the bridge that makes the RUNTIME's TLS
stacks follow the same resolution — one config, every plane; the
canonical runtime images stay pristine (trust material flows at run
time, never a per-org rebuild).

- **The wire.** The dispatcher (shim / bootstrap) resolves netconfig
  ONCE per process and conveys the verdict to the driver by exporting
  `TEBAKO_TLS_PLATFORM_ROOTS` / `TEBAKO_EXTRA_CA` into the handoff env —
  env inheritance is the wire (spec 00 §10: no second hand-written
  copy, no second config read in the driver).
- **The PEM planes (ruby / python / everything openssl- or
  curl-fashioned).** When either var is in force, the driver's cert
  convention (§2's `SSL_CERT_FILE` row, spec 22 §4) materializes a
  MERGED bundle instead of the image's bare `cert.pem`: the image roots
  + the enumerated platform store (rustls-native-certs; the driver is
  not size-gated) in platform mode, or the image roots + the parsed
  `extra_ca` PEMs in additive mode. The merged bundle lives under the
  same resources cache with the same digest discipline (spec 22 §4's
  write-once + per-boot rehash), content-keyed by the merge inputs.
  Precedence is the §2 row's unchanged: a user's real host-path
  `SSL_CERT_FILE` always wins; the stale in-VFS spelling is still
  rewritten. Platform + additive simultaneously is the netconfig
  layer's named error, never the driver's.
- **The operator CA store (tebako#541; spec 22 §4's Rule R4 owns the
  mechanics).** The machine-wide `$TEBAKO_HOME/trust/ca/*.pem` store
  merges into the same bundle WITHOUT a conveyed verdict too — an image
  cert + the store merges when no verdict exists; no image cert (the
  POSIX case) + a non-empty store builds the bundle from the enumerated
  platform store plus the store PEMs. The wire is unchanged (the driver
  reads the store itself — it is not size-gated; the loader plane
  conveys nothing new). The same fail-closed rule covers a corrupt
  store file.
- **The java plane.** The JVM is a spawned child (spec 30), not a
  driver boot — its bridge rides the §2.2 interp_env chain on the
  dispatcher side: in platform mode on windows the chain additively
  appends `-Djavax.net.ssl.trustStoreType=Windows-ROOT` to
  `JAVA_TOOL_OPTIONS` (the JVM trusts the OS store natively; additive
  merge, never a stomp). The `extra_ca`-on-java shape (a materialized
  PKCS12 truststore + `-Djavax.net.ssl.trustStore`) is the open
  sub-item of roadmap 81 — until it lands, `extra_ca` with a spawned
  java edge in force yields a loud journal line naming the gap, never
  a silent partial-trust boot.
- **Fail closed.** A malformed `extra_ca` PEM, an unenumerable
  platform store, or an unwritable merge destination is a named boot
  error (65 class) — never a silent fall back to the image bundle
  alone, which would surface as inscrutable TLS errors deep in the
  payload. There is no verify-off spelling.

### 2.4 The `TEBAKO_PACKAGE_PATH` contract (tebako#1303)

A pressed package's bootstrap process resolves its own canonical executable path and hands off to the runtime executable, so inside the payload the OS process (`Process.argv0` and equivalents) names the runtime executable, not the installed package. The driver exports `TEBAKO_PACKAGE_PATH` so a packaged application can identify the package file it is running from, which is the target a self-updater must replace. The variable is the language-neutral contract; no runtime-specific patch is required.

The value is the absolute canonical path of the package executable whose slot the boot mounts (the first slot-backed package image in the handoff; the file must carry a tpkg trailer — a bare `.tfs` image is never a package executable). Symlinks are resolved to the real target, and on windows the `\\?\` verbatim prefix is stripped so the value is an ordinary drive or UNC path. The driver derives the value from the handoff and overwrites any inherited `TEBAKO_PACKAGE_PATH`; a boot with no slot-backed package image (managed `tebako run`/shim dispatch, bare-image checks, standalone runtime boots) sets the variable to the empty string. The variable is a boot-contract variable (preserved by the credential scrub, spec 03 §2.10), is inherited by child processes, and a nested package boot replaces it with the inner package path. A nested package boot is a fresh namespace: the interposed exec that launches a pressed package executable (a file carrying a tpkg trailer) removes the outer shim insertion and namespace contract — the preload variable (`LD_PRELOAD`/`DYLD_INSERT_LIBRARIES`), `TEBAKO_TFS_MOUNTS`, the jail contract (`TEBAKO_JAIL`, `TEBAKO_JAIL_SOURCE`, `TEBAKO_JAIL_JOURNAL`, `TEBAKO_HARDENED`), `TEBAKO_PRELOAD_SHIM`, `TEBAKO_LOADER_INTERPOSED`, `TEBAKO_OVERLAYS`, `TEBAKO_DECRYPT`, `TEBAKO_RUNTIME_IMAGE`, `TEBAKO_RUNTIME_DLL`, `TEBAKO_PACKAGE_PATH`, `TEBAKO_MATERIALIZED_MIRROR` and `TEBAKO_VFS_DRIVE` — from the child environment instead of re-asserting it, so the inner bootstrap and its runtime establish their own mounts and jail from the inner manifest. Every other child keeps the child-env contract re-assertion (spec 22 §3). An application that needs a replacement target must treat an empty or absent value as unavailable and must never fall back to `Process.argv0` or the runtime executable path.

### 2.5 The lazy env image's boot set (tebako#1438)

A LAZY_SEEDING env image (spec 39 §4) may arrive with a **boot set**:
the runtime release card's `image.startup` list (runtime-manifest
MINOR 5 — spec 39 §4.1), which the loader copies into the seed
descriptor's `startup` array beside the image. The driver reads it
from the store entry at the mount open and maps each entry's image
extent onto the locked 4 MiB group indices; it then fetches that set
in ONE bounded-parallel burst (`TEBAKO_PREFETCH_CONCURRENCY` in-flight
requests, each retried, answers installed in ascending group order)
BEFORE the mount. Every fetched group verifies against the blksum
sidecar's digest exactly as a demand fetch does; a group the burst
does not land is recorded and demand-paged by its touching read, and
the burst never fails the mount or the boot (a missing, torn, or stale
boot set is simply a boot set that fetches nothing useful). A release
card without `image.startup` and a descriptor without `startup` behave
exactly as before.

**The boot record.** After the mount — before the background seal
thread starts and before the interpreter's first read — the driver
reports what the boot phase pulled from the wire (`boot_bytes`, the
lazy byte source's cumulative wire-byte counter) on two best-effort
channels: the tebako-log journal line `event=lazy-boot image=<n>
startup=<n> groups=<n> cached=<n> seeded=<n> failed=<n> bytes=<n>
boot_bytes=<n> concurrency=<n>`, and the trace bus's `prefetch` op
(spec 25; `docs/spec/schemas/trace-event.yaml`). Both are
observational: neither gates, delays, or refuses a boot. The
`tebako-bench` `boot-bytes` cell (spec 27 §10.5) reads the trace
event.

## 3. File IO semantics

The runtime's IO MUST route mounted paths through the TFS layer
(`tebako_fs_*` or an equivalent in-process VFS): read-only payload
images; host paths pass through subject to the jail policy; writes to
payload images fail EROFS. Two implementation patterns (spec 07 §8):
patched-interpreter io-routing (ruby) or the preload interposition shim
(unmodified dynamic binaries).

## 4. Exit codes

The runtime preserves the loader's named codes (65–81 — spec 06 §4's
table is the allocator; this spec's own 78 rows included) when the failure
is loader-side; runtime-side failures use the interpreter's own codes.
`--tebako-extract` is the runtime-side option riding the user-arg
passthrough: dump mounted images to disk and exit 0.

## 5. Provenance

A runtime payload's manifest (spec 03) declares `provides` {engine,
version, abi_line, platform} + `built_from` — the dispatcher's
compatibility check consumes exactly these fields.

## 6. Implementation and contract version

The reference implementation is `crates/tebako-driver` (Rust, staticlib
+ rlib) — the v1 C++ `tebako-main` driver is retired. The driver
executes in one of two patterns: LINKED into the interpreter exe
(factory-built runtimes — the reference form) or as the WRAPPER exe
defined in spec 29 (repacked runtimes); both patterns declare the same
contract. Runtimes whose driver implements this document's widened
grammar (image-path triples, bare-file slot tokens, env-image-first
multi-mount, direct `--tebako-entry` execution) declare
**`contract_version` 2** in their release manifest (spec 06 §6); the
compiled-in constant (`tebako_driver_contract_version()`) and the
manifest must agree.

## 7. The windows materialize tier (locked 2026-09-17)

A runtime whose interpreter CANNOT consume the driver's mounted images —
the zero-patch contract: no io-routing patches, and windows has no
preload interposition tier (spec 22 §2) — boots on windows from
EXTRACTED host trees instead. This section is a boot-time behavior
tier, not a wire change: §1's grammar, the mount table, and every
verification step are untouched, and **POSIX is unchanged** — the tier
never engages there (POSIX runtimes read the mounts directly, ruby's
patched IO being the reference case).

**The trigger is a grant, never a heuristic.** The runtime's env image
manifest (`/__tpkg__/manifest.yaml`, kind `runtime`) declares
`provides.windows_boot: materialize` (spec 03 §2.2,
`payload-manifest.yaml` schema_minor 11 — old readers ignore the key and
keep the mounted-boot behavior, which for such a runtime is its standing
named refusal). On windows, after the env image and payload mounts are
established and verified exactly as §1 describes, the driver reads that
manifest: the grant present selects this tier; absent, the boot proceeds
exactly as before.

**Extract.** Every mounted image of the boot — the env image first,
then each payload triple in order — is extracted as a TREE (not per
file; spec 22 §4's class-R per-file discipline is the per-file ancestor
of this one) into the exec cache:

```
<TEBAKO_EXEC_CACHE>/trees/<tree-key>/        the extracted image tree
<TEBAKO_EXEC_CACHE>/trees/<tree-key>.tfs-digest   the verification record
```

- `<tree-key>` is the image's own content key — the store sidecar's
  sha256 prefix (the exec cache's segregation idiom, spec 22 §6), with
  the slot number appended (`-<slot>`) when the image is a package
  region, so two slots of one package never share a tree; a no-store
  dev boot keys the path, exactly as the cache root itself does.
- **Write-once, tmp+rename, per-entry flock.** Extraction streams the
  mounted tree into a per-process staging dir
  (`.<tree-key>.part-<pid>`), hashing in flight (per file the
  tfs-merkle-1 file construction; the tree digest is the sha256 over the
  sorted walk's `D <rel>/` / `F <rel> <merkle>` lines), then renames the
  record into place BEFORE the tree — content without a record is
  foreign by construction, and a partial tree is never visible at the
  final path. Installed files are read-only (Rule R3). Concurrent boots
  serialize on the per-entry flock (120 s timeout, then a named error
  with the stale-lock hint — the store's spec 05 §4 discipline). The
  walk lists each image's OWN entries (the image-native listing, not
  the interpreter-facing mount-merged one): a sibling mount BELOW the
  walked point — the env image at `A:/t` beside a payload at the drive
  root `A:/` — extracts into its own tree by its own key, and its
  boundary name never joins this walk (or the walked image's tree).
- **Digest-pinned reuse.** A cached tree is served only after it
  re-verifies against its record (the host tree re-walked and re-hashed
  to the recorded digest). A match is served with zero extraction — the
  second boot is free. A mismatch, a missing record, or a corrupt
  record is the cache tampered or corrupt: the tree is wiped and
  re-extracted ONCE from the (mounted, verified) image; a tree that
  still fails verification after re-extraction is the named 70
  (`EX_TEBAKO_SHA`), never a silently served corruption. Extraction IO
  failures mid-tree are named 74s with the staging dir abandoned (never
  renamed into place). A tree holding a symlink or a special entry is a
  named 74 — the tier extracts regular files and directories only.
- **The trust chain is untouched.** Images are verified at
  fetch/install (spec 09) and mounted exactly as before; the tier only
  changes WHERE the interpreter's bytes are read from. The record pins
  the cache tree to the bytes the verified image served; the per-boot
  re-walk pins the tree to the record.

**Rewire.** With the trees in place the driver rewires the handoff for
the interpreter's plain host IO:

- `TEBAKO_MOUNT_ROOT` is set to the extracted env-image tree (a
  drive-qualified host path) — the era-2 rbconfig pattern
  (`ENV["TEBAKO_MOUNT_ROOT"] || <baked>`, generalized to any runtime)
  then resolves every runtime-relative path onto plain host files. This
  is the tier's own rewiring, NOT a §1 user override: the
  `mount_root_override` layout grant does not gate it (the runtime opted
  in by declaring the tier), and the driver's own mounts were already
  established at the baked root before the var is set.
- The mount-discovery surface (§2's `TEBAKO_MOUNT_<SLUG>` table) points
  at the extracted HOST dirs, not the VFS points — a consumer reading a
  co-mounted payload's files reads host files, as the interpreter must.
- The §3.2 dependency bin dirs on `PATH` (spec 22 §3.2) name the
  extracted HOST dirs too (`<trees>/<key>/<bin>` per dependency mount,
  through the same mount→host map the discovery export consumes) — the
  host loader's `PATH` search cannot resolve the VFS spelling, so a
  VFS-spelled lead silently resolved nothing (the xml2rfc windows
  leg's mingw DLLs, which only a beside-the-pyd staging could reach
  before this).
- The rewritten argv's entry (§1) resolves to its host path inside the
  extracted tree of the image that mounted it.
- **Respawn.** The driver also exports `TEBAKO_MATERIALIZE_BOOT=1` with
  the rewired root. A boot that finds the marker present treats an
  inherited `TEBAKO_MOUNT_ROOT` as the tier's own state — both are
  scrubbed BEFORE §1's override is read (the child's driver mounts at
  the baked root, re-derives the tier from the env image's grant, and
  serves the cached trees). Without the marker an inherited root keeps
  §1's semantics exactly.
- The mounts stay established for the driver's own reads (manifests,
  spawn planning) for the process's life; the interpreter simply never
  consults them.

**The jail deviation (documented, loud).** Host IO under an extracted
tree cannot be interposed, so on a windows-materialize boot
`TEBAKO_JAIL` does not confine the payload's reads of host files —
there is no VFS on the consumption path to enforce it. POSIX mounts
enforce the jail exactly as spec 08 describes. A boot under the tier
emits a LOUD notice to stderr naming the deviation, once, before the
interpreter handoff.

**Exit codes** stay inside the loader's named allocation: 65 (a tier
declared on a corrupt/lying manifest surfaces through the existing
manifest checks), 70 (a tree that fails verification after its one
re-extraction), 74 (extraction IO failure, a symlink/special entry in
the tree, the flock timeout). Runtime-side failures keep the
interpreter's own codes (§4).

**The POSIX load tier (tebako#1444).** The windows tier above keeps the
exec-cache copy; a POSIX materialization rides the same exec cache with
a delivery tier that changes WHERE the verified bytes land, never what
they are or how they verify — spec 22 §6 owns the rules. Linux serves a
self-contained native extension's `dlopen` from an anonymous
`memfd_create` file (`/proc/self/fd/<N>`), so those bytes never reach a
filesystem; macOS delivers the persistent `tebako-dlcache` copy by
`clonefile(2)` from the content-addressed `tebako-blobs/<digest>` store
(a hardlink or a plain copy where cloning is unavailable). Every
refusal — a non-APFS volume, a failed `clonefile`, a refused
`memfd_create` or executable mapping of the memfd (the tier probes
`PROT_EXEC` before answering), a module with an in-image dependency —
falls back by
name to the copy the tiers above already materialize, and
`TEBAKO_NO_LOAD_TIER=1` forces that copy on every platform. The tier
adds no handoff variable: it is process-internal to the engine, and
every verification step of §1 is untouched.

## 7a. The invoked program name (tebako#237)

The driver exports `TEBAKO_PROGRAM_NAME` on every entry handoff: the
NAME the dispatch selected — the bare `--tebako-entry` keyword
verbatim, or the entry path's basename (the gem-binstub convention)
for the path form. The ruby patch assigns `$0`/`$PROGRAM_NAME` from it
at interpreter start, so CLI frameworks that read the program name
(the Thor/option-parser class) see the program the user ran, not the
resolved in-VFS script path. The variable is a read-once handoff: it
sits on the boot-contract side of the credential scrub (spec 03
§2.10) and payloads cannot flip it for children.

## 7b. Co-mounting run-time-resolved payloads (tebako#460)

A payload slice the boot needs but the package did not embed resolves at
first run per spec 05 §4a, then co-mounts EXACTLY like an embedded slot:
the loader hands the driver the same `--tebako-image <path>:<slot>:<mount>`
triple — the driver cannot tell an embedded slot from a cache-resolved one,
and never may (one code path, spec 05 §4a's rule). The resolution happens
BEFORE the handoff (bootstrap standalone / shim managed); a named 75-class
error (unresolvable), a trust error (digest mismatch), or 65 (a DEPENDS
cycle) fires at resolution time — the driver's mount contract is unchanged.

## 8. The min-runtime floor (spec 03 §2.9, tebako#666)

Every payload manifest the driver reads at boot — the app payload's, a
spawned provider's, the env image's own — is gated on the declared
`min_runtime_tebako` floor against the runtime's own tooling version
(the driver crate version the factory built the exe from; the store
grammar names the runtime by it):

- **Clean parse, floor above the runtime:** the boot refuses with the
  named stale-runtime error — "the runtime is too old for this
  payload's manifest (needs X, have Y); update the runtime — the
  payload is not at fault". The key is additive and old-reader-safe, so
  a manifest can parse fine and still be too new for the runtime's
  semantics.
- **Parse failure, floor above the runtime:** the manifest almost
  certainly uses grammar this runtime predates. The driver reads the
  floor by a tolerant top-level scan of the raw YAML
  (`PayloadManifest::declared_min_runtime_tebako`) and rewords the
  refusal to the same stale-runtime message — NEVER "corrupt manifest /
  self-description lies", which blames the wrong artifact (the
  tebako#666 failure class: mount-ancestor routes on pre-#616 runtimes,
  spec-32 `kind: executable` edges on pre-spec-32 runtimes).
- **No floor, or a satisfied floor, or an unreadable scan:** the
  existing wording and codes stand unchanged.

The refusal keeps the manifest class's exit code (65,
`EX_TEBAKO_MANIFEST`) — the wording, not the code, is the contract
change; the loader-side resolution floor (spec 05 §5) is what keeps a
stale runtime from being picked in the first place.
