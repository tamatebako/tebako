# wasm32-wasi deploy guide

The `wasm32-wasi` target collapses the per-platform runtime pair into ONE
portable pair — a wasm interpreter module plus its environment image
(spec 17 §1a) — and a pressed pure-Ruby payload is one portable `.tfs`:
mount it at the POSIX runtime root `/__tfs__` under any wasm host.
This page covers the deploy paths, the AOT module cache, and what is
verified versus still open.

Normative contract: `docs/spec/17-runtime-driver-contract.md` §1a.
Sample app + host templates: [`examples/wasi/`](../examples/wasi/README.md).
Component-model evaluation: [`docs/wasi-component-model-plan.md`](wasi-component-model-plan.md).

## What you need

1. **A wasi runtime pair in the store** — the module plus its env image
   and `.sha256` anchor under
   `$TEBAKO_HOME/runtimes/ruby-<lv>-<ver>-wasi-wasm32/`
   (`tebako-runtime-<ver>-ruby-<lv>-wasi-wasm32` and `…tfs`). Resolution
   is cache-only: a shim never downloads (spec 05 §3).
2. **A press for the wasm target.** `tebako press --platform wasm32-wasi`
   is LimniFS-only and shared-runtime only (the host shim resolves the
   pair from the store; a wasm press cannot stitch a native runtime), and
   it refuses a Gemfile project by name (the Gemfile deploy executes the
   runtime pair; the wasm pair is executed by a wasm host). The press
   resolves the release's `tebako-bootstrap-<version>-wasi-wasm32` asset
   (the portable bootstrap module, spec 19 §3.3); a release with no such
   asset is the named 141 refusal.
3. **A host** with a WASI preview1 runtime: the stock `wasmtime` CLI,
   Wasmer, a per-host native host shim (`tebako-wasm-shim` — the open
   piece of #1309, see [Status](#status-and-open-pieces)), or a managed
   platform with the caveats below.

## Press, then run the guest contract

```sh
tebako press -r examples/wasi -e hello.rb \
  --platform wasm32-wasi --mode shared-runtime --format limnifs \
  -o hello.tfs
```

The pressed `hello.tfs` is a **lean wasm package**: the portable wasm
bootstrap module as its prefix, the payload as slot 0 (`format:
limnifs`, `mount: /__tfs__`), and the tpkg trailer carrying the
`runtime_ref` (`ruby@4.1.0;tebako=0.18.0;image`). `tebako inspect
hello.tfs` reads it back:

```
package: hello (tpkg v1, lean, launcher_abi 1)
  bootstrap: 112,058 B (portion before slot 0)
  runtime_ref: ruby@4.1.0;tebako=0.18.0;image (resolution hint; lean)
  slots:
    [0] 1,332 B @ 112,058  format: limnifs  mount: /__tfs__
```

Because the file carries a trailer, the image triple names slot `0` (a
packaged file has no whole-file `-` slot, spec 17 §1). Every host runs
the same launch plan, owned by `tebako_wasm::plan_boot`
(`crates/tebako-wasm`):

| piece | value |
|---|---|
| preopen 1 | `$TEBAKO_HOME/runtimes/…/` → `/tebako/env` (read-only) |
| preopen 2 | the package's directory → `/tebako/payload/0` (read-only) |
| env | `TEBAKO_RUNTIME_IMAGE=/tebako/env/<env-image>.tfs` |
| argv | `<module> --tebako-image /tebako/payload/0/hello.tfs:0:/__tfs__ --tebako-entry /__tfs__/local/hello.rb <user args…>` |

The preopens are the only path by which image bytes reach the guest —
the images are mounted, never extracted. The driver inside the wasm
interpreter mounts them through the same TFS fabric as a native boot.
Preview1 boundaries: no sockets, no threads, no process spawn, no
load-time native extensions (pure-language payloads).

## Recipes

The sample app is [`examples/wasi/hello.rb`](../examples/wasi/hello.rb) —
pure Ruby, no gems. Each recipe runs (or would run) the same pressed
`hello.tfs` against the same runtime pair.

### wasmtime CLI (reference)

`examples/wasi/wasmtime/run.sh` maps the guest contract onto the stock
`wasmtime` CLI:

```sh
wasmtime \
  --dir "$PAIR_DIR::/tebako/env" \
  --dir "$(dirname hello.tfs)::/tebako/payload/0" \
  --env TEBAKO_RUNTIME_IMAGE=/tebako/env/<env-image>.tfs \
  "$MODULE" \
  --tebako-image /tebako/payload/0/hello.tfs:0:/__tfs__ \
  --tebako-entry /__tfs__/local/hello.rb
```

(Older wasmtime CLIs spell the preopen `--mapdir GUEST::HOST`.) The
module must be the wasm32-wasip1 interpreter; wasmtime's own module
cache keeps the compiled form after the first run. The script also
warms the tebako AOT cache with `tebako-wasm-aot precompile` when that
tool is on PATH (see [The AOT module cache](#the-aot-module-cache)).

### Wasmer

`examples/wasi/wasmer/run.sh` runs the same module under `wasmer run`
(`--dir=HOST:GUEST`, `--env`, args after `--`). Wasmer's Cranelift
backend compiles on first run and serves its own cache afterwards; the
guest contract is identical.

### Cloudflare Workers — WASI subset caveats (not supported today)

Workers runs on V8 isolates with **no WASI preview1 host** and no host
filesystem preopens. `examples/wasi/cloudflare/` records the shape and
the gaps: the env image and payload would have to arrive as in-memory
bytes (R2) behind an in-isolate preview1 implementation, the runtime
env image exceeds the Workers module size cap and cannot be bundled,
and CPU limits apply to interpreter startup. A Ruby payload on Workers
also cannot use sockets/threads/spawn under preview1. Treat the folder
as a design sketch, not a deployment recipe.

### Fermyon Spin — component-model sketch

Spin runs component-model (preview2) components with an HTTP trigger;
the runtime module is a preview1 command. A working recipe needs the
wasi-preview1 adapter to lift it into a `wasi:cli/run` component plus a
tiny HTTP wrapper (see `docs/wasi-component-model-plan.md`). Spin's
static `files` mounts are read-only guest paths and map the two
spec-17 preopens cleanly (`/tebako/env` and `/tebako/payload/0`).
`examples/wasi/spin/spin.toml` records the manifest shape.

## The AOT module cache

Each host compiles the portable module once. wasmtime's internal cache
does this implicitly for the wasmtime host; tebako's own store cache
(spec 17 §1a) makes the compiled form an explicit, content-addressed
store entry the host shim loads instead of recompiling:

```
$TEBAKO_HOME/wasm-aot/<host>/<engine-version>/<module-digest>.cwasm          # 0444
$TEBAKO_HOME/wasm-aot/<host>/<engine-version>/<module-digest>.cwasm.sha256   # trust anchor
$TEBAKO_HOME/wasm-aot/<host>/<engine-version>/<module-digest>.cwasm.origin   # provenance
```

- **Key**: module sha256 × resolved wasmtime version
  (`tebako_wasm::ENGINE_VERSION`, flowed from `Cargo.lock`) × the host
  release-asset spelling (`macos-arm64`, `linux-gnu-x86_64`, …).
- **Store rules** (spec 05 §3): tmp + rename, read-only entry, `.sha256`
  anchor (`"<sha>  <file>\n"`) as the commit point, `.origin` marker.
- **Hit**: the anchor is verified, then the artifact is deserialized —
  no compile. **Miss**: compile, store, boot. **Tampered / unanchored /
  malformed anchor**: named refusal (`AotError::Tampered` /
  `MissingAnchor` / `MalformedAnchor`); the host refuses the boot rather
  than recompiling over it — remove the entry to recompile. A failure to
  *write* the entry is reported as `AotReport::CompiledStoreFailed` and
  the boot proceeds on the compiled module.

Operator surface (`tebako-wasm`'s `tebako-wasm-aot` binary; build it
with the engine feature: `cargo build -p tebako-wasm --features wasmtime
--bin tebako-wasm-aot`):

```sh
tebako-wasm-aot path  <module> [--home <dir>]   # derived entry path
tebako-wasm-aot check <module> [--home <dir>]   # 0 hit / 1 miss / 70 refused
tebako-wasm-aot precompile <module> [--home <dir>]  # compile + store (exit 69 without the feature)
tebako-wasm-aot bench <module> [--iterations N] [--home <dir>]
```

Exit codes: 0 ok, 1 miss, 64 usage, 65 unreadable module/key refusal,
69 engine not linked, 70 trust-anchor refusal.

### Measured cold compile vs warm load

Measured with `tebako-wasm-aot bench` against the real wasm32-wasip1
bootstrap module (`cargo build --target wasm32-wasip1 -p
tebako-wasm-bootstrap`), wasmtime 48.0.12 built in the workspace's dev
profile (`CARGO_PROFILE_DEV_DEBUG=0`), on `aarch64-macos`:

```
$ tebako-wasm-aot bench target/wasm32-wasip1/debug/tebako-wasm-bootstrap.wasm --iterations 5 --home $H
module=…/tebako-wasm-bootstrap.wasm module_bytes=112058 cwasm_bytes=343488
iterations=5 compile_ms=4.218 load_ms=0.476 speedup=8.86
```

Cold `Module::new` averages ~4.2–5.6 ms across runs; the anchor-verified
`Module::deserialize` ~0.48–0.55 ms (≈9–10×) — the AOT cache turns
compile time into a load. (The dev-profile engine inflates the absolute
numbers; the ratio is the property.) A benchmark-suite / covenant row
for this measurement is not yet wired into `tebako-bench` — the CLI
`bench` verb is the reproducible command and is the intended harness
input.

## Status and open pieces (#1309, #1457)

Verified in this worktree (on `aarch64-macos`):

- **`tebako press --platform wasm32-wasi` runs end-to-end** with a
  store carrying the `wasi-wasm32` bootstrap module and a
  `wasi-wasm32` runtime pair (`ruby-4.1.0-0.18.0-wasi-wasm32`):
  `tebako press -r . -e hello.rb --platform wasm32-wasi --mode
  shared-runtime --format limnifs -o hello.tfs` exits 0, writes
  `hello.tfs` (114,447 B; lean package, bootstrap 112,058 B, slot 0
  limnifs at `/__tfs__`), and `tebako inspect hello.tfs` reads back the
  `runtime_ref` `ruby@4.1.0;tebako=0.18.0;image`. (The runtime pair and
  env image in that run were fixtures standing in for the published
  pair; the press executed against them from the store, offline.)
- `tebako press --platform wasm32-wasi` accepts the target, records
  `platforms: [wasm32-wasi]` on the payload, refuses the unsupported
  combinations by name (C-backed format, self-contained, Gemfile, suite),
  resolves the `wasi-wasm32` bootstrap asset by its release-asset
  spelling, and reaches the runtime resolver (`crates/tebako-cli` tests).
- The portable bootstrap module builds for `wasm32-wasip1` and embeds
  the artifact-info card (`crates/tebako-wasm-bootstrap`).
- The host shim's contract layer — store resolution
  (`resolve_wasm_pair`), the preopen plan (`plan_boot`), the wasmtime
  binding (`WasmtimeHost`), and the AOT cache (`tebako_wasm::aot`) — is
  implemented and tested, including a full run of a WASI module through
  the binding (preopens, env, argv, exit code) and the AOT hit/miss/
  tamper paths.
- The `tebako-wasm-aot` surface precompiles, validates and measures a
  real wasm32-wasip1 module.

Open pieces, named:

1. **The per-host `tebako-wasm-shim` binary.** The library surface
   (`tebako_wasm::shim::run`, `WasmtimeHost::with_aot_cache`) is ready;
   the shipped native host-shim CLI (argv parsing, payload selection,
   version chain) is #1309 work and does not exist in this change. Until
   it ships, use the wasmtime/Wasmer CLI recipes above.
2. **A two-host end-to-end demonstration.** The acceptance asks for a
   pressed artifact run under the host shim on `aarch64-macos` and
   `x86_64-linux`. It cannot be demonstrated here: the host shim binary
   is open (1), the `wasi-wasm32` runtime pair is not published in the
   local store, and the `tebako-bootstrap-*-wasi-wasm32` release asset
   exists only on a release cut after the wasi-wasm32 leg lands. The
   library-level run and the AOT cache are exercised in tests on this
   host (`aarch64-macos`).
3. **A `tebako-bench` / covenant row** for the AOT cold-vs-warm
   measurement.
4. **Workers / Spin adapters** — both blocked on platform-side WASI
   support (preview1 host on Workers; preview1→preview2 wrapper on Spin).
