# Cloudflare Workers — WASI subset caveats (not supported today)

Workers runs JavaScript on V8 isolates, and V8's WebAssembly engine has
**no WASI preview1 host**. The wasm32-wasi runtime pair therefore does
not run on Workers as-is. The shape below is the mapping a future
adapter would have to build — recorded so the gap is named, not guessed
at.

## What does not map

| spec-17 §1a piece | Workers reality |
|---|---|
| preopen `/tebako/env` (host directory, read-only) | Workers has no host filesystem; the env image must arrive as bytes (embedded/R2/KV) behind an in-isolate WASI preview1 `fd_*`/`path_open` implementation |
| preopen `/tebako/payload/0` | same — the pressed `.tfs` bytes have to be served from an in-memory VFS |
| `TEBAKO_RUNTIME_IMAGE` env | fine (`--env`-equivalent: the Worker passes env bindings into the instance) |
| module size | Workers caps script + wasm size (1 MiB free, 10 MiB paid); the ruby env image is far larger — it cannot be bundled in the Worker; a Workers deployment would resolve it from R2 at request time |
| CPU time / wall time | Workers CPU limits make interpreter startup + a full runtime boot a paid-plan workload |
| sockets / threads / spawn | Workers offers fetch()/Durable Objects, but preview1 has none of them — the Ruby payload stays pure-language (spec 17 §1a boundaries) |

## The mapping shape (sketch, untested)

`worker.js` shows the structure: an in-isolate WASI preview1 import
object backed by in-memory bytes (the env image and the payload from
R2), then `WebAssembly.instantiateStreaming` with the spec-17 argv. It
is a starting point for a Workers WASI shim — **it is not a working
deployment today** and CI does not exercise it.

`wrangler.toml` names the R2 bucket the two images would live in.
