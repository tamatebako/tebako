# benchmarks/ — the spec 27 harness documents

**CI tooling, never shipped.** Nothing here is part of the released
product; `crates/tebako-bench` is absent from `release.yml`'s binary set
by design. The contract is `docs/spec/27-benchmarks.md`.

## The documents (SSOT — workflows read these, never hardcode)

- `suite.yaml` — the metanorma suite (v2 tebako vs v1 packed-mn): the
  compile workloads (document, argv, expectations, timeout), the three
  comparison targets (`v1-packed-mn` / `v2-shim` / `v2-fat`), the author
  loop (the `v2-tools` arm priming-presses `fixtures/author-loop/` at
  acquisition; `author-repress` re-presses it per measured run and
  `author-first-run` boots the pressed package), and the run policy
  (warmup 1, warm 5 interleaved, cold 2).
- `suite-runtime.yaml` — the runtime comparison suite (on-system vs
  tebako): five interpreter workloads per runtime (boot / fib / stdlib /
  ioread / statloop) for ruby, python, and java, plus the concurrency
  axis (`ruby-statloop16` / `python-statloop16` — the tree walk from 16
  threads, spec 27 §11.3), the POSIX map tier (`python-mmap`, spec 20
  §10.3), and the materialize
  cell's pair: `ruby-spawn` (an in-image `gem --version` with the host
  PATH pinned away) running on `tebako-ruby` and on `extract-ruby` (the
  `tfs-extract` arm — the same runtime ref's env image extracted whole
  by the release's `tfs` tool). The `on-system-<lang>`
  arms are the CI-provisioned toolchains, version-pinned to the tebako
  runtimes under test; the `tebako-<lang>` arms are the factory runtime
  pairs (exe + env image) fetched sha256-verified. The harness asserts
  version parity before measuring — a mismatch gaps BOTH arms of the
  pair. The declared baseline is `on-system` (the report's ratio column
  is "vs on-system").
- `covenant.yaml` — the per-axis budgets (spec 27 §11.1; covenant 2.0,
  tebako#1448). Every cell
  carries a `source:` block the report's `--metrics` producer derives
  from the run's dashboard: workload suffix selectors, target prefix
  (with an optional `baseline` override for ratio/speedup), mode,
  measure (wall | rss), shape (ratio | speedup | absolute |
  teardown-delta | first-output), worst-of aggregation. The `covenant` subcommand
  evaluates the produced metrics: `over` fails the gate, `absent` is
  the named coverage gap. Covenant 2.0 publishes parity as the bound
  (steady CPU `ge` 0.85× native, IO `ge` 0.7×, first-response `le` 1.25×
  the same runtime's native interpreter per runtime class) while the
  absolute fail-safe caps stay (first-response/boot-to-entry ≤ 3.0 s,
  memory peak ≤ 640 MiB). Budgets the suites do not yet measure —
  `boot-bytes`, `concurrency.scaling16.ratio`, `update-bytes`,
  `store-size`, `mmap-heavy` and the per-runtime first-response rows —
  live in the additive `planned:` list (schema MINOR 1): no bound, an
  `acceptance` target as prose and a `source` where a dashboard
  selection exists; the evaluator skips them (a planned row never passes,
  trips or disappears). **The verdict artifact also carries the fleet
  witness (tebako#1071)**: per cell, `native_drift` (the native arm's
  median ÷ its own rolling median over the last ≤8 published runs, read
  from the bench-history trend feed the fan-in hands the producer via
  `--history`), `pair_delta` (the current paired per-iteration ratio ÷
  its rolling median), and the full `witness` record (the leg the
  worst-of aggregate kept + its runner image identity, `image_changed`
  vs the previous published run, and `history_entries` — the leg's own
  published-entry count — included). On a trip the cell's `class`
  names the reading: `fleet-move` (native drift large, pair delta
  small), `regression` (the tebako arm moved against a flat native
  arm), `mechanical` (the bound, not the pair, moved — neither arm left
  its healthy band, or the leg has zero published entries and the trip
  is the bound's first fleet calibration), or `ambiguous` (both arms
  moved divergently) — adjudication is a read of the artifact.
  Degraded witnesses with history on record are explicit `null`s with
  the reason in `note`. The trip proof is a 10% injection
  (`TEBAKO_BENCH_INJECT=<cell-or-axis>:<factor>` — `0.90` on a `ge`
  cell, `1.10` on a `le` cell; `crates/tebako-bench/tests/covenant_injection.rs`
  pins the raised and new axes).
- `cross-system/systems.yaml` — the controlled cross-system benchmark
  (spec 27 §12, tebako#1344): the compared mechanisms (tebako, Docker/OCI,
  Nix, uv, npm, Bun, conda, native host) with pinned versions and their
  declarations (daemon/VM, jail, signing, reproducibility — what each
  mechanism includes and does not include), the shared fixtures under
  `cross-system/fixtures/`, the rows (one target per mechanism ×
  workload), and the canonical methodology fields whose serialization +
  sha256 make runs comparable. `honest_wins` records where competitors
  win; the comparison page renders it verbatim.
- `competitive/competitive.yaml` — the competitive benchmark lane
  (spec 27 §13, tebako#1389): the language families with one shared
  fixture app each, the pinned competitor mechanisms (PyInstaller,
  Nuitka, bun compile, deno compile, pkg, nexe, AppImage, Docker/OCI) with
  their structured isolation posture (filesystem policy, resource caps,
  signature/provenance), the rows (mechanism × family: build, run, size,
  offline), and the canonical methodology fields. Every competitor is
  optional: an absent tool is a `present: false` row with a named reason.
  `docs/competitive-benchmark.md` is the methodology + reproduction guide.
- `platforms.yaml` — WHERE: triplet → runner (+ alpine container for musl
  legs), the packed-mn tag for the v1 arm, and the named gaps
  (`v1_asset: null`, `v2_payload: false`, `runtime_gaps` for the runtime
  suite's declared gaps — python on windows-ucrt64 until its windows
  tier ships).
- `fixtures/` — vendored workload sources, byte-pinned to their upstream
  commits (see each file's comment in suite.yaml), plus `fixtures/java/`
  (the runtime suite's .java sources, compiled once in-leg with the
  on-system javac; both JVMs run the same .class files) and
  `fixtures/author-loop/` (the bare ruby project the author-loop cells
  press and boot — no Gemfile, so the re-press measures the press
  pipeline, never dependency work).

Validate any suite document after editing:

```
cargo run -p tebako-bench -- validate --kind suite benchmarks/suite.yaml
cargo run -p tebako-bench -- validate --kind suite benchmarks/suite-runtime.yaml
cargo run -p tebako-bench -- validate --kind cross-suite benchmarks/cross-system/systems.yaml
cargo run -p tebako-bench -- validate --kind competitive-suite benchmarks/competitive/competitive.yaml
```

The cross-system harness validates rows and reports with the same gates:
`validate --kind cross-rows <rows.json>` and `validate --kind cross-report
<report.json>`.

## Running

Locally (one triplet — the one you're on):

```
cargo build -p tebako-bench
./target/debug/tebako-bench run --suite benchmarks/suite.yaml \
  --platforms benchmarks/platforms.yaml --triplet macos-arm64 --out out
```

Merging triplet results into the report + dashboard (+ the covenant
metrics, with the fleet witness reading the bench-history trend feed):

```
./target/debug/tebako-bench report legs/*/out/results.json \
  --md report.md --json dashboard.json \
  [--metrics covenant-metrics.json --history latest-trend.json]
```

Appending a run's dashboards to the trend feed (the fan-in's job):

```
./target/debug/tebako-bench trend --release v2.8.8 --date 2026-09-17 \
  --dashboard dashboard.json --dashboard dashboard-runtime.json \
  [--previous trend.json] --out trend.json
```

Exit codes (spec 27 §8): `0` ok · `1` every arm failed/unavailable (the
artifacts are still written — a red matrix is a deliverable) · `2`
operational fault.

### Cross-system benchmark (spec 27 §12)

One documented command reproduces at least one row locally and writes
byte-identical methodology fields:

```
benchmarks/cross-system/run.sh --row native:hello-runtime \
  --out out/cross-native-hello-runtime
```

`run.sh` runs `tebako-bench cross run` for the selected row(s) (all
targets when `--row` is absent; `TEBAKO_BENCH_BIN` picks the binary, else
it builds the debug binary) and then renders `report.md` + `report.json`
beside `rows.json` and `methodology.json`. The lower-level commands:

```
./target/debug/tebako-bench cross run --suite benchmarks/cross-system/systems.yaml \
  --out out/cross [--row <mechanism>:<workload>]... [--iterations N]
./target/debug/tebako-bench cross report --suite benchmarks/cross-system/systems.yaml \
  --rows out/cross/rows.json --md out/cross/cross-report.md \
  --json out/cross/cross-report.json --signature none \
  --source-commit <40-hex> --tag <tag>
```

A missing competitor binary is an explicit `unavailable` row (a loud
skip, never a pass); a version that does not contain the row's pin is a
`failed` row. The report is a spec 47 verdict (`kind: benchmark`) plus
the `cross_system` block, with per-asset `.sha256` sidecars; the
comparison page carries the honest competitor wins and the exact rerun
command for every row.

### Competitive benchmark (spec 27 §13)

```
benchmarks/competitive/run.sh --out out/competitive
benchmarks/competitive/run.sh --row tebako:python --tebako-bin target/debug/tebako \
  --out out/competitive --runner "local dry run"
```

`run.sh` runs `tebako-bench competitive run` for the selected row(s) (all
targets when `--row` is absent; `TEBAKO_BENCH_BIN` picks the binary, else
it builds the debug binary; `--tebako-bin` / `TEBAKO_BENCH_TEBAKO_BIN`
replaces the `tebako` program for a dry run against a locally built
binary), then renders `competitive-verdict.json` + `competitive-page.md` +
`methodology.json` beside `rows.json` and their sidecars. The verdict is a
spec 47 verdict (`kind: benchmark`) with `benchmark_verdict_schema: 1` and
the `competitive` block; validate it with

```
./target/debug/tebako-bench validate --kind competitive-verdict out/competitive/competitive-verdict.json
```

A competitor that is not installed is an explicit `unavailable` row with
`present: false` and the named reason; a present tool whose build or run
fails is a loud `failed` row with `present: true`. Publishable numbers
come from the scheduled workflow on a quiet runner; a local run is a
correctness dry run.

## CI

`.github/workflows/benchmark.yml` runs on `workflow_dispatch` and
`release: published` only — never per-PR. The leg matrix is generated
from `platforms.yaml`; each leg runs the metanorma suite (musl legs
inside the pinned alpine container) and the runtime suite (on the host,
against the provisioned ruby/python/java). The fan-in job fetches the
bench-history branch's `latest/trend.json` (the fleet witness's rolling
baseline), merges each suite's per-triplet `results.json` files into
`report.md` + `dashboard.json` and `report-runtime.md` +
`dashboard-runtime.json`, evaluates the covenant — the "Gate on the
covenant" step prints every tripped cell's witness line and class —
and on release AND dispatch runs publishes all four to the
`bench-history` branch — under the per-run entry (`<tag>/` or
`run-<run-id>/`) and the `latest/` mirrors — refreshes
`latest/trend.json` (the release-over-release feed, capped at the last
20 releases), and fires a `bench-update` repository_dispatch at
tebako.org (soft-fail: the site's nightly rebuild is the fallback).

`.github/workflows/cross-benchmark.yml` (spec 27 §12) runs the
cross-system matrix weekly and on release publishes:
`benchmarks/cross-system/systems.yaml` against best-effort provisioned
pinned competitors. It validates the report, signs it when the release
signing plane is armed (previous complete release's pinned `tebako-pkg`),
and publishes the report, page, rows, methodology, sidecars and
signature arms to `bench-history` under `cross-system/<run>/` and
`cross-system/latest/`, then dispatches `bench-update` at tebako.org.

`.github/workflows/competitive-benchmark.yml` (spec 27 §13) runs the
competitive lane weekly (Tuesday 04:41 UTC), on `workflow_dispatch` and on
release publishes — never per-PR, never required. It provisions the pinned
competitors best-effort, runs the lane on `ubuntu-24.04`, validates the
verdict, and hands it to the existing durable-verdict lane
(`.github/workflows/lib/verdict-publish.sh`) — signed classical + PQC when
the signing plane is armed, release assets on a release event, a workflow
artifact otherwise — then mirrors to `bench-history/competitive/` and
dispatches `bench-update`.

## Reading the numbers

Median is the headline; **min is the cross-noise-comparable figure** on
shared runners (noise inflates, never deflates). Speedups are vs the
suite's baseline arm (the metanorma suite: v1-packed-mn; the runtime
suite: on-system) on the same triplet × workload × mode; a missing
baseline arm renders "—". Cold runs (caches wiped) are install/first-boot
metrics and are reported separately from warm runs; on-system arms have
no cold story (the toolchain's provisioning time is not tebako's
comparison). Peak RSS is file-backed-inclusive — mmap'd image pages are
reclaimable under memory pressure, so a tebako arm's RSS delta overstates
its real memory cost. The old world is frozen at the packed-mn tag's
metanorma-cli while the v2 payload is current — compare ratios, not
absolutes.
