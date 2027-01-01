# The boot waterfall differential (spec 25 §9.5, spec 27 §11.2)

`differential.sh` runs the same workload through `tebako trace run --timing`
with the preload shim enabled, disabled (`TEBAKO_TRACE_NO_PRELOAD=1`), and
with the eager runtime install (`TEBAKO_RUNTIME_LAZY=0`), then renders each
capture with `tebako trace explain --timing`.

```sh
benchmarks/waterfall/differential.sh \
  --tebako-bin target/debug/tebako \
  --pkg path/to/app \
  --out out/waterfall
```

Reading the artifacts:

- `<case>.waterfall.json` (`waterfall_schema: 1`) — the per-phase table
  with `dur_us` and the counter deltas (`opens`, `stats`, `reads`, `bytes`,
  `blocks_decompressed`, `decompressed_bytes`, `decompress_us`), plus the
  `slowest_phase`, `top_paths`, and `top_blocks`.
- `<case>.chrome-trace.json` — the same timeline for `chrome://tracing`.
- `<case>.txt` — the human explanation naming the slowest phase.

The `shim` and `interpreter-init` deltas between `on` and `off` are the
preload-shim tax; a workload that requires the interposition (a native
extension reading the VFS through raw libc) fails under `off` by design —
that is the "where applicable" exclusion. `eager` takes effect at
resolution/install time: run the install step with `TEBAKO_RUNTIME_LAZY=0`
before the timing run to compare the seeding path.

This directory is benchmark tooling (spec 27 §0): never a shipped artifact.
