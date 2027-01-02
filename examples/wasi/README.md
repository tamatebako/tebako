# wasm32-wasi deployment recipes

The `wasm32-wasi` runtime pair is ONE portable pair — a wasm interpreter
module plus its environment image (spec 17 §1a) — and a pressed
pure-Ruby payload is one portable `.tfs`. The recipes here show how the
same three pieces reach four wasm hosts:

| host | directory | shape | status |
|---|---|---|---|
| wasmtime CLI | [`wasmtime/`](wasmtime/run.sh) | direct preopen + spec-17 driver contract | reference recipe (host CLI needed) |
| Wasmer | [`wasmer/`](wasmer/run.sh) | `wasmer run` preopen + env | reference recipe (host CLI needed) |
| Cloudflare Workers | [`cloudflare/`](cloudflare/README.md) | in-memory WASI subset | **not supported today** — caveats in the README |
| Fermyon Spin | [`spin/`](spin/spin.toml) | static file mounts + preview2 wrapper | **sketch** — needs a preview1→preview2 component wrapper |

The full write-up is [docs/wasi-deploy.md](../../docs/wasi-deploy.md);
the component-model evaluation is
[docs/wasi-component-model-plan.md](../../docs/wasi-component-model-plan.md).

## The one app

[`hello.rb`](hello.rb) is the pure-Ruby hello every recipe runs. Press
it for the wasm target (LimniFS-only, shared-runtime only — the host
shim resolves the pair from the store):

```sh
tebako press -r examples/wasi -e hello.rb \
  --platform wasm32-wasi --mode shared-runtime --format limnifs \
  -o hello.tfs
```

The press needs a `tebako-bootstrap-<version>-wasi-wasm32` bootstrap
asset (a release built with the wasi-wasm32 leg) and a `wasi-wasm32`
runtime pair in the store (`$TEBAKO_HOME/runtimes/ruby-<lv>-<ver>-wasi-wasm32/`:
the module, the `.tfs` env image and its `.sha256` anchor).

## The guest contract every recipe maps

The host shim's plan (`tebako_wasm::plan_boot`) preopens exactly two
directories and passes the spec-17 driver contract unchanged:

- `$TEBAKO_HOME/runtimes/…/` → `/tebako/env` (read-only), so the guest
  env image is `/tebako/env/<image>.tfs`, exported as
  `TEBAKO_RUNTIME_IMAGE`;
- the payload's directory → `/tebako/payload/0` (read-only), so the
  guest payload is `/tebako/payload/0/hello.tfs`;
- argv: `<module> --tebako-image /tebako/payload/0/hello.tfs:0:/__tfs__
  --tebako-entry /__tfs__/local/hello.rb <user args…>`.

The pressed `hello.tfs` is a lean wasm package: the portable wasm
bootstrap module as its prefix, the payload as slot 0 (`format:
limnifs`, `mount: /__tfs__`), and the tpkg trailer with the
`runtime_ref` — so the image triple names slot `0` (a packaged file has
no `-` whole-file slot, spec 17 §1), and the app's entry lives at
`/__tfs__/local/hello.rb`. A wasm payload is portable: it mounts at the
POSIX runtime root `/__tfs__` and carries no host executable suffix
(spec 17 §1a).

## Not exercised in CI

The wasmtime/Wasmer/Spin/Cloudflare recipes need a host CLI or platform
account that CI does not carry; the repo's tests exercise the same
contract in-process (`crates/tebako-wasm`: `plan_boot`, `launch`,
`WasmtimeHost` over wasmtime 48.0.12) and the AOT cache through
`tebako-wasm-aot`. Treat the host CLIs' flag spellings as documented
against the versions named in each recipe; the guest contract (preopens,
env, argv) is the part that must not change.
