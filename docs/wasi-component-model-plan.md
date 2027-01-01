# WASI component model (0.3+) — evaluation and plan

Status: **EVALUATION PLAN — no support claimed.** The supported wasm
target remains WASI preview1 (`wasm32-wasi`, spec 03 §3, spec 17 §1a).
Nothing in this document is implemented; it records what the component
model changes for tebako, what would have to be built, and the gates
that would start the work.

## Where tebako stands (preview1)

- The runtime pair is ONE portable pair per engine line: a
  `wasm32-wasip1` interpreter module plus its `.tfs` env image
  (`tebako-runtime-<ver>-<lang>-<lv>-wasi-wasm32` + `…tfs`), published
  by the runtime factory and resolved cache-only from the store.
- The host shim's contract layer lives in `crates/tebako-wasm`:
  `plan_boot` (the preopen contract), `shim::run`, and the wasmtime
  binding `WasmtimeHost` over wasmtime 48.0.12's preview1 (`p1`) surface.
  The AOT cache (`tebako_wasm::aot`) is keyed by (module sha256, engine
  version, host).
- The guest contract is the unchanged spec-17 driver contract:
  `--tebako-image <guest-path>:<slot|->:<mount> … --tebako-entry <argv0>
  <args…>` with `TEBAKO_RUNTIME_IMAGE` in the environment; the images
  reach the guest through read-only preopens at `/tebako/env` and
  `/tebako/payload/<i>`.
- Preview1 boundaries (spec 17 §1a): no sockets, no threads, no process
  spawn, no load-time native extensions. Payloads are pure-language
  only.

## What the component model changes

WASI 0.2 (preview2) replaces the preview1 `fd_*`/`path_open` surface with
typed WIT interfaces (`wasi:cli`, `wasi:filesystem`, `wasi:io`, …) and
runs **components** rather than core modules. WASI 0.3 adds async,
streams and futures (`wasi:io` async, `wasi:cli` async) on top of the
component model.

| preview1 piece today | component-model counterpart |
|---|---|
| core module with `_start` | component exporting `wasi:cli/run.run` (command) or `wasi:http/incoming-handler` (server) |
| argv / env via `args_get` / `environ_get` | `wasi:cli/environment.get-arguments` / `get-environment` |
| preopens (`fd 3`, `fd 4`) | `wasi:filesystem/preopens.get-directories` — same read-only directory capability, typed handles |
| stdio via fd 0/1/2 | `wasi:cli/stdin`, `stdout`, `stderr` resources |
| no sockets | `wasi:sockets` (TCP/UDP) — the first real capability widening |
| no threads | still no OS threads; 0.3's async/streams give cooperative concurrency, not `pthread_create` |
| no process spawn | still none (`wasi:cli` has no spawn; a future `wasi:cli/command` extension is unsettled) |
| no dynamic linking | shared-everything / shared libraries remain unsettled — no gem native-extension ABI |
| interpreter module built for `wasm32-wasip1` | ruby would need a `wasm32-wasip2` build (or the wasi-preview1 adapter lifting the preview1 module into a component) |

The important observation for tebako: **the spec-17 driver contract it
relies on (argv, env, read-only directory preopens) has a direct typed
counterpart**, so the contract itself does not need reshaping. What
changes is the host binding (a component linker instead of a core-module
linker) and the guest driver's WASI surface (preview2 resource calls
instead of `fd_*` imports).

## Evaluation questions

1. **Runtime readiness.** Can the ruby runtime factory publish a
   `wasm32-wasip2` pair (or a preview1-adapter-lifted component pair)
   that runs the pure-Ruby hello? What are the size, startup, and RSS
   numbers against the preview1 pair?
2. **Driver compile for `wasm32-wasip2`.** `tebako-driver` + `tfs`
   (LimniFS-only) must compile for the target, with the WASI-specific
   paths (open-flag translation, trust bridge, lazy mount, materialize)
   re-expressed against `wasi:filesystem` resources. The compiled-out
   named `ENOTSUP` set of spec 17 §1a stays the ceiling.
3. **Host binding.** `WasmtimeHost` gains a `wasmtime::component` path:
   `Component::new` / `deserialize`, a `Linker` wiring `wasi:cli` and
   `wasi:filesystem/preopens` (read-only), stdio, and capability posture
   identical to today (no inherited network unless a payload declares a
   socket edge later, no inherited host env, argv verbatim).
4. **Managed hosts.** Spin and Cloudflare Workers are component-model
   hosts. A `wasi:http/incoming-handler` wrapper (one request → one
   command invocation) is the shape that would unlock them; it is a new
   host artifact, not a change to the payload contract.
5. **AOT cache.** wasmtime serializes components the same way
   (`Component::serialize`/`deserialize`); the cache key would gain an
   artifact-kind segment (`module` / `component`) additively — a
   `schema_minor` bump on the store layout, not a key-meaning change.
6. **Axis naming.** Whether preview2 is a new spec-03 triplet
   (`wasm32-wasip2`) or a runtime-line facet of `wasm32-wasi` is a
   spec-03 decision (`tpkg::Platform` is the single owner); it must not
   be decided in a crate.

## Gates that start the work

No code lands from this plan until all three hold:

- the runtime factory has a delivered `wasm32-wasip2` (or adapter-lifted)
  runtime pair — the pair is the artifact everything else consumes
  (releases are the interface);
- `tebako-driver` and the tfs crate compile for `wasm32-wasip2` in a
  spike branch with the LimniFS-only closure (extend
  `ci/wasi-tfs-compile.sh` with the target);
- a requested deploy target that preview1 cannot serve (Spin, Cloudflare
  Workers, or a payload needing 0.2+ sockets) is named as the driver.

## What stays true regardless

- Preview1 (`wasm32-wasi`) remains the supported and shipped target; the
  component model is additive when it arrives.
- The spec-17 driver contract, the store layout, the preopen namespace
  (`/tebako/env`, `/tebako/payload/<i>`) and the AOT cache key stay the
  contract; preview2 is a new host binding and a new runtime line, not a
  fork of the model.
- Preview1's boundaries (no sockets/threads/spawn/native extensions)
  remain true for preview1 payloads forever.

## Owners

`crates/tebako-wasm` (host binding, AOT cache), `crates/tebako-driver` +
`crates/tfs` (guest WASI surface), `crates/tpkg` (platform axis),
`tebako-runtime-ruby` (the wasip2 runtime line). This document records
the plan only; no implementation claim is made.
