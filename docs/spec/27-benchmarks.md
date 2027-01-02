# Spec 27 — Benchmarks: the tebako-bench harness contract

Status: IMPLEMENTED (spec-first per spec 14; slice 0 spikes executed
2026-08-25 — §9 records the evidence; the suite/platforms documents,
schemas, the `tebako-bench validate` surface, the sampler, the
acquisition slice, the run engine, the report renderer, and
`.github/workflows/benchmark.yml` have landed; amended 2026-09-17 —
the speedup baseline generalization (§2/§7), the on-system-vs-tebako
runtime comparison suite (§10), and the bench-history publication
plumbing with the release-over-release trend feed (§11); amended
2026-11-21 — the covenant's four absent cells are sourced: the
first-output stamp and the teardown-delta shape (§4, §11.1), the
materialize cell's spawn/extraction arms (§10.6), the author loop's
v2-tools arm and press workloads (§2, §11.1), and the workload
`targets` allowlist (§2, §10.2); amended 2026-11-21 — the fleet
witness (tebako#1071): the runner image identity in the result
document (§6), the paired per-iteration ratio on the dashboard (§7),
the trend feed's additive rss/image fields (§11), and the covenant
verdict's per-cell `native_drift`/`pair_delta` with the trip
classification (§11.1); amended 2026-12-02 — the interpreter-workload
axes as covenant cells (tebako#1167): the `first-output` shape and
the boot-to-entry / warm-compile / mounted-vs-native cells (§11.1);
amended 2026-12-07 — the class-aware gate (tebako#1203): an `over`
cell fails the release only when its witness implicates the product
(`regression` / `ambiguous` / unclassifiable); `fleet-move` and
`mechanical` pass with note, so infra drift and first calibrations
stop red-ing releases (§11.1.1); amended 2026-12-28 — the controlled
cross-system benchmark (tebako#1344): the `systems.yaml` matrix, the
`cross run`/`cross report` surface, the canonical methodology digest,
the spec 47 verdict report + comparison page, and the scheduled
publication (§12); amended 2027-01-01 — the boot waterfall attribution
(tebako#1446): the per-phase timeline artifact (§11.2) and the shim
on/off + lazy differential inputs; amended 2027-01-01 — the decompressed-block cache's
steady.io measurement note (tebako#1442, spec 20 §9): the cell, the
counter signature, the control arms, the memory axis (§14); amended
2027-01-02 — covenant 2.0 (tebako#1448): the raised parity bounds
(steady CPU ≥ 0.85× native, steady IO ≥ 0.7×, first-response ≤ 1.25× the
native interpreter per runtime class, the absolute fail-safe caps kept),
the new axes — boot-bytes, 16-way concurrency, update-bytes, store-size,
mmap-heavy and per-runtime first-response — as gated rows or PLANNED rows
with named gaps (§11.1.3), the 10% injection proof, and the shape the
published page consumes (§11.4))
Depends on: 00 (locked invariants), 02 (tpkg wire format), 05
(resolution and cache), 14 (engineering process), 16 (distribution —
slim/fat), 17 (runtime driver contract), 19 (bootstrap distribution),
20 (limnifs backend)

Tebako's benchmark harness answers one question with numbers a third
party can audit: **how does the v2 tebako stack compare to the v1
packed-mn release executables on the same document, on the same
machine, in wall time, CPU time, and peak memory?** The harness is a
Rust binary (`tebako-bench`, crate `crates/tebako-bench`), three
authored documents (`benchmarks/suite.yaml`, `benchmarks/platforms.yaml`,
plus vendored fixtures), two versioned JSON Schemas
(`schema/tebako-bench-suite-v1.schema.json`,
`schema/tebako-bench-result-v1.schema.json`), and one GitHub workflow
(`.github/workflows/benchmark.yml`). This spec is the contract those
artifacts implement.

## 0. Frame — what the harness is, and is not

- **CI tooling, never shipped.** `tebako-bench` is a workspace crate
  that builds and runs in CI (and locally for development) and is
  NEVER a shipped artifact: it is not added to `.github/workflows/release.yml`'s
  binary set, not published to any release page, not installed by any
  installer. The crate root carries a comment stating this boundary.
  The audience law (§root AGENTS.md) is unaffected: nothing a user or a
  payload developer runs ever involves this crate.
- **The no-shell-out law applies to tooling too** (invariant 1 is
  written about shipped artifacts; the harness obeys it by choice,
  because that uniformity is exactly what lets one implementation serve
  all seven triplets, musl and Windows included). All downloads are
  in-process HTTP (the workspace's HTTP crate), all archive handling is
  in-process (`omnizip`/`tar`), all measurement is in-process FFI
  (§4). The harness never shells out to `time`, `curl`, `git`,
  `Measure-Command`, or any platform tool.
- **No vcpkg, no TFS dependency.** The crate is pure Rust. It must
  build in the pure-Rust CI legs (the `test-windows` package set) —
  it never links dwarfs-t, sqfs, or rnp. It *drives* the product
  binaries; it does not link them.
- **Never per-PR.** Benchmarks run on `workflow_dispatch` and on a
  released tag only. A per-PR benchmark would be noise (shared
  runners) and a cost bomb, and it would put the harness on the merge
  critical path where it does not belong. The released-tag arm is a
  dispatch from `release.yml`'s `finalize`, not the `release:
  published` event: the release object is created with the job's
  `GITHUB_TOKEN`, and that token's events fan out to no workflow
  (tebako#913).
- The harness **reports**; it does not gate. There is no performance
  regression refusal in this spec. Named gaps (§6) are data, not
  failures of the product under test.

## 1. The three arms (targets)

Every benchmark row is one **target** — a way of obtaining and running
the payload. Three kinds exist; a suite declares one target of each
kind unless an arm is genuinely meaningless for the suite.

| kind | What it is | The contract it represents |
|------|-----------|---------------------------|
| `v1-exe` | A packed-mn release asset (per-triplet `.tgz` or `.exe`), sha256-verified against its `.sha256.txt` sidecar, executed directly | "Download one file, run it, zero install" — the old world |
| `v2-press` | A fat tpkg assembled in-leg from published, sha256-verified artifacts: bootstrap + payload image slot + runtime slot | The v2 artifact with the same one-file contract (spec 16's fat form) |
| `v2-managed` | `tebako install <name>@<version>` from a registry, dispatched through the shim with a warm store | v2's primary distribution form (slim/managed, spec 16) |

**Structural asymmetries are part of the report, never hidden:**

- The v1 stack merges env+app in one embedded image and extracts to the
  host at run time; v2 mounts the env image and the payload image as
  two co-mounted images (spec 17). The comparison is apples-to-apples
  at the *user contract* level (one file, one command, one document),
  not at the mechanism level.
- packed-mn's Windows asset is aibika-packed, not tebako-v1; the
  platforms document carries a `v1_note` saying so, and the report
  labels the row "old world (aibika)". It is included because it is
  what users actually downloaded.
- **Version skew is accepted and documented**: the old world is frozen
  at the packed-mn tag's metanorma-cli (v1.14.4 ↔ metanorma-cli 1.14.4)
  while the v2 payload the suite pins is 1.17.0. Rebuilding a v1 package
  of a current metanorma resurrects retired tooling and is forbidden
  (AGENTS.md §10). The skew is conservative in the v2 arms' favour: the
  older metanorma does less work than a 1.17.0 package would, so the v1
  timings read faster than a same-version v1 package and the reported v2
  ratio is understated. Every report footer carries the skew note.
- The v2 image format (`dwarfs` today, `limnifs` when the writer can
  carry the tree — §9 spike b) is recorded per result
  (`versions.image_format`); numbers across formats are never mixed in
  one statistic.
- **The suite pins the dispatch version** (amended 2026-09-18): every
  v2-arm shim dispatch — priming, measured, and the cold reprime's
  measured run — carries `TEBAKO_<TOOL>_VERSION=<version>` derived from
  the target's `payload: name@version` (`<TOOL>` is the payload name,
  uppercased, `-`→`_`). The version chain's env tier makes the suite's
  declared version win over the registry default, so a variant-suffixed
  default line (e.g. `1.16.9-ruby4.0`) can never misdispatch a suite
  that asked for the bare `1.16.9`.

## 2. The suite document (`benchmarks/suite.yaml`)

The suite is the authored SSOT for *what runs*. YAML (invariant 6),
`schema_version: 1`, validated against
`schema/tebako-bench-suite-v1.schema.json` by `tebako-bench validate`
and cross-checked against the crate's serde model in unit tests (the
tpkg pattern: schema and model kept MECE by the cross-check).

```yaml
schema_version: 1
name: metanorma-v1-vs-v2
workloads:
  - id: compile-small-iso                 # ^[a-z0-9][a-z0-9-]*$
    source: {kind: vendored, path: benchmarks/fixtures/test-iso.adoc}
    argv: ["compile", "{doc}", "--type", "iso", "--agree-to-terms"]
    expect: {exit: 0, files: ["test-iso.xml"]}
    timeout_s: 600
  - id: compile-medium-rice
    source: {kind: git, url: https://github.com/metanorma/mn-samples-iso,
             ref: <40-hex pinned commit>, path: sources/.../document-en.adoc}
    argv: ["compile", "{doc}", "--agree-to-terms"]
    expect: {exit: 0, files: ["document-en.xml"]}
    timeout_s: 900
targets:
  - {id: v1-packed-mn, kind: v1-exe}
  - {id: v2-shim, kind: v2-managed, payload: "metanorma@1.17.0",
     registries: ["tfs:github:tebako-packages/metanorma"]}
  - {id: v2-fat, kind: v2-press, payload: "metanorma@1.17.0", fat: true,
     registries: ["tfs:github:tebako-packages/metanorma"]}
run_policy: {warmup: 1, repetitions: 5, cold_repetitions: 2, interleave: true}
```

Contract rules:

- **workloads** — a document to compile plus the expectation. `source`
  is one of:
  - `kind: vendored` — a file committed in the repo (`path` relative to
    the repo root). For tiny, CI-proven fixtures only.
  - `kind: git` — a public git-hosted tree at a **pinned 40-hex
    commit** (`ref`). The harness fetches the host's archive-of-commit
    over HTTPS in-process and extracts it in-process (never a `git`
    shell-out — invariant 1); `path` selects the document inside the
    tree. Floating refs (branch names, tags) are a named error:
    reproducibility is the point of the pin.
- `{doc}` is the ONE argv substitution: the workload document's path in
  the run's scratch directory. Anything else is literal. (The spec 26
  checks contract's `{scratch}` rule, applied to the document itself.)
- `expect`: `exit` (default 0) and `files` — scratch-relative outputs
  that must exist and be non-empty (the spec 26 §1 `expect.files`
  rule). A run that misses its expectation is recorded with
  `status: "failed"` (§6); it is not retried silently and never
  enters statistics.
- `timeout_s` is per single run. Expiry kills the child (process group
  on POSIX, job object on Windows — §4) and records
  `status: "timeout"`. A benchmark run may be slow; it may never hang
  the leg.
- `opt_in: true` workloads are skipped unless the run explicitly opts
  in (e.g. a dispatch input). Use for workloads needing credentials —
  the OIML r060 document (Futura PT fonts live in the private
  fontist-formulas repo) is the canonical case. A skipped opt-in
  workload emits NO rows at all (it is not a gap — nothing was asked).
- **targets** — see §1. `v2-managed`/`v2-press` carry `payload`
  (`name@version`) and `registries` (spec 04 references). `v1-exe`
  takes its asset from the platforms document (§3). The runtime
  comparison suite (§10) adds two more kinds: `on-system` (the host
  toolchain binary, CI-provisioned) and `runtime-exe` (a tebako
  runtime pair fetched sha256-verified from its factory release);
  §10.5 adds `runtime-exe-lazy`, §10.6 adds `tfs-extract`
  (whole-image extraction, timed like any other target), and §11.1
  adds `v2-tools` (the author loop's tooling arm).
- **baseline** (amended 2026-09-17) — optional; names the arm the
  report's speedup column is computed against. The value is either an
  exact target id or a PREFIX matching exactly one target per
  workload (the runtime suite's `baseline: on-system` pairs
  `on-system-<lang>` against `tebako-<lang>` per workload; each
  workload belongs to one runtime, so the prefix resolves
  unambiguously). When absent, today's law holds: the baseline is the
  cell whose target id starts with `v1`. The declared baseline flows
  into the result document (`baseline: {target, label}`) so the
  report merge — which never sees the suite file — keeps the rule;
  the dashboard mirrors it as a top-level `baseline` block (additive;
  older dashboards without it stay valid).
- **workloads without a document** (amended 2026-09-17) — `source`
  is optional. A source-less workload runs with an empty scratch
  cell as its cwd; `{doc}` in such a workload's argv is a validation
  error. `expect.files` may be empty (interpreter workloads assert
  on the exit status alone). Two more argv substitutions join
  `{doc}`, resolved per target at run time:
  - `{fixture}` — the ioread data file (§10): for `runtime-exe`
    targets its path INSIDE the mounted fixture image; for every
    other kind the host path of the harness-generated fixture.
  - `{classes}` — the directory of the in-leg compiled Java classes
    (§10's compile-once rule); the host path for every kind.
- **The workload kind and the arm allowlist** (amended 2026-11-21) —
  `kind: exec` (the default) runs the target's measured program with
  the workload argv; `kind: press` runs the v2-tools arm's staged
  `tebako` CLI with the argv (the author loop's re-press, §11.1) and
  requires `source`, a non-empty argv, and an explicit `targets`
  allowlist naming v2-tools arms only — exactly one press workload per
  v2-tools arm (the arm presses one project at acquisition; two would
  be an ambiguity). `targets`, when present on ANY workload, REPLACES
  the §10.2 id-prefix routing law: the workload runs on exactly the
  named arms (each must exist — a validation error otherwise). The
  `tfs-extract` and `v2-tools` arms are excluded from the prefix
  law's every-target fallback: their run content is fixed by the kind
  contract, so only allowlisted workloads land on them. `argv` may be
  EMPTY on an exec workload (the target's program runs bare — the
  pressed package's first run). One more substitution joins the set:
  - `{package}` — the press-kind run cell's package output base path
    (the platform suffix is the press's own append).
- **run_policy** — `warmup` full runs per (workload × target) before
  any measurement (primes the fontist/relaton/OS caches);
  `repetitions` measured warm runs per (workload × target);
  `cold_repetitions` measured cold runs (§5); `interleave: true`
  rotates targets A/B/C per iteration so runner drift decorrelates
  across arms. `interleave: false` runs each target to completion in
  turn (debugging only).

## 3. The platforms document (`benchmarks/platforms.yaml`)

The triplet → runner + asset mapping lives here, not in the workflow —
the workflow's matrix is generated FROM this document, so a platform
change is one authored edit. YAML, `schema_version: 1` (its structural
gate is the crate's serde model; a versioned JSON Schema may follow in
a later schema revision).

```yaml
schema_version: 1
packed_mn: {repo: metanorma/packed-metanorma, tag: v1.14.4}
triplets:
  linux-gnu-x86_64:  {runner: ubuntu-24.04,     v1_asset: metanorma-linux-x86_64.tgz,      v2_payload: true}
  linux-gnu-arm64:   {runner: ubuntu-24.04-arm, v1_asset: metanorma-linux-aarch64.tgz,     v2_payload: true}
  linux-musl-x86_64: {runner: ubuntu-24.04, container: alpine:3.21, v1_asset: metanorma-linux-musl-x86_64.tgz, v2_payload: true}
  linux-musl-arm64:  {runner: ubuntu-24.04-arm, container: alpine:3.21, v1_asset: null,    v2_payload: true}   # v1 arm is the gap
  macos-arm64:       {runner: macos-14,         v1_asset: metanorma-darwin-arm64.tgz,      v2_payload: true}
  macos-x86_64:      {runner: macos-15-intel,   v1_asset: null,                            v2_payload: true}   # v1 arm is the gap (dropped after ~v1.13)
  windows-ucrt64:    {runner: windows-latest,   v1_asset: metanorma-windows-x86_64.exe,    v2_payload: true, v1_note: aibika-packed}
```

- The seven triplets are the release workflow's platform vocabulary —
  the same spelling, so a benchmark row joins against a release row
  without a translation table.
- `v1_asset: null` and/or `v2_payload: false` are not skips: each
  produces an explicit `unavailable` row per workload (§6) with the
  reason named. Gaps are data.
- `container` (musl legs) names the image the leg builds and runs
  inside — the harness itself is one pure-Rust implementation, so the
  container is the whole difference.
- The packed-mn POSIX `.tgz` layout is a **single-member gzipped tar
  carrying one executable** named `metanorma-<platform>` at the root
  (§9 spike c) — extraction is: decompress, take the one member, mark
  it executable. The Windows asset is the aibika `.exe` itself
  (optionally zip-wrapped per the release page).

## 4. The sampler semantics

One in-process sampler spawns the target and records the run. Platform
shell tools are forbidden (they are absent or flavor-divergent exactly
where the matrix needs uniformity: no `/usr/bin/time -v` on macOS,
busybox `time` on alpine, no peak working set in `Measure-Command`).
FFI is quarantined in `src/sys/{posix,windows}.rs` per the workspace
rule (unsafe only inside FFI boundary modules).

- **Wall time** — `std::time::Instant` around the spawn→wait span.
  Unit: seconds, f64, recorded as `wall_s`.
- **First output** (added 2026-11-21) — the sampler also timestamps the
  child's first write to its captured stream: the run log is
  append-mode, so the baseline is the log's length at spawn and the
  ~2 ms poll loop records the instant the length first grows past it
  (POSIX: inside the `wait4` loop; Windows: the same poll inside the
  job-object wait). A child that wrote and exited inside one tick is
  caught by one final post-reap read, recording the reap instant — the
  upper bound (the output preceded the exit), so the derived teardown
  delta reads favorably and the covenant trips only on an observed
  tail. Recorded as `first_output_s` (seconds from spawn), absent when
  the child never wrote. This is the teardown cell's raw material
  (§11.1's `teardown-delta` shape): wall − first-output on the same
  cell is the exit tail a finished dispatch shows.
- **CPU time** —
  - POSIX: `libc::wait4(pid, …)` reaps the measured child itself, so
    the returned `rusage` is the child's OWN (utime/stime exact).
    This replaces the originally drafted `getrusage(RUSAGE_CHILDREN)`
    delta — **amended 2026-08-25, when the sampler landed**: that
    counter's `ru_maxrss` is a *running maximum* over every child the
    process has ever reaped, so after one big child the
    (after − before) RSS delta is 0 forever and runs 2..N would record
    garbage peak RSS. `wait4` has no such contamination and still
    gives exact per-child CPU. The sampler polls `wait4(WNOHANG)` on a
    ~2 ms tick against the deadline. The one-measured-child-at-a-time
    discipline still stands (it keeps wall/timeout semantics clean and
    matches the Windows handle model), even though wait4 makes
    cross-child CPU/RSS contamination impossible by construction.
  - Windows: the measured unit is the child's TREE, not the child
    (`CreateProcessW` is not `exec`: a v2 arm starts `tebako` or
    `tebako-shim`, which spawns the runtime exe and waits, so the direct
    child's own counters describe a launcher — 16 ms of CPU in front of a
    55 s compile, tebako#927). `QueryInformationJobObject(JobObjectBasicAndIoAccountingInformation)`
    reports `TotalUserTime`/`TotalKernelTime` summed over every process
    the job has held, terminated ones included; user/kernel are 100-ns
    `LARGE_INTEGER`s converted to seconds. Recorded as `cpu_user_s` /
    `cpu_sys_s`; statistics use their sum as `cpu_s`. Read BEFORE the job
    is closed — the counters die with the handle. When no job exists (a
    runner that forbids assignment) or its accounting is unreadable, the
    sample falls back to `GetProcessTimes` on the child's own handle and
    says so on stderr.
- **Peak RSS** —
  - Linux/musl: the child's own `VmHWM`, polled from
    `/proc/<pid>/status` on the same ~2 ms tick and recorded as the
    maximum read (VmHWM is monotone while the mm lives; a zombie
    reads 0). **Amended 2026-11-08:** `wait4`'s `ru_maxrss` was the
    original source here too, and it is wrong on Linux — the kernel
    inherits the high-water mark across fork+exec, so any child whose
    own peak is below the harness's reports the harness's peak as a
    constant floor. Proven before the fix: a parent holding 150 MiB
    sees `python3 -c pass` report ~162 MB (control: ~8 MB), and the
    v2.8.73-era CI legs read the harness's own constant for every
    on-system child (143.4 MiB on linux-gnu-x86_64, 137.9 MiB on
    linux-gnu-arm64) while the tebako arms — above the floor — varied
    for real (bench run 42456544287). A child unreadable in /proc for
    its whole life falls back to `ru_maxrss` with a stderr note naming
    the floor hazard. KiB → bytes at record time, as before.
  - macOS: `ru_maxrss` from the `wait4` reap, bytes as reported. XNU
    does not inherit the mark across exec (verified with the same
    experiment: the child reads its own ~8 MB with and without the
    parent's 150 MiB resident), so `wait4` stays the source there.
  - Windows: `PeakJobMemoryUsed` from
    `QueryInformationJobObject(JobObjectExtendedLimitInformation)` — the
    tree's peak committed memory in bytes, already normalized, and the
    same tree the CPU numbers describe. The direct-child fallback uses
    `K32GetProcessMemoryInfo` → `PeakWorkingSetSize` (bytes, already
    normalized).
  - `VmHWM`/`ru_maxrss`/`PeakJobMemoryUsed`/`PeakWorkingSetSize` are
    high-water marks of the measured process (the tree, where the
    platform needs a
    launcher) — per-run peak, not a sample series. That is the metric
    (process comparison), and it is deliberately not a Ruby-heap
    profiler: the comparison target is the process, not the
    interpreter's allocator.
- **Timeouts** kill the whole child tree (POSIX: the child's process
    group; Windows: the job object) and record `status: "timeout"`.
- One sampler process = one child at a time = one leg's sequential
  matrix. Cross-leg parallelism is the workflow matrix's job, never
  the sampler's.

## 5. Modes: warm and cold

- **warm** — the steady-state compile: store primed (v2 runtime +
  payload installed/resolved), payload caches primed by the warmup
  run(s). Warm runs measure *the compile*, and only warm runs enter
  the compile statistics.
- **cold** — the first-boot experience: before EACH cold run the
  harness wipes the per-stack caches and measures the whole thing
  (acquisition included).
- **The hermetic bench home** (amended 2026-08-25 from the original
  host-home wording — same wipe set, hermetic location): every spawned
  child runs with `HOME` (and `USERPROFILE` on Windows) set to
  `<out>/home`, `TEBAKO_HOME` set to `<out>/home/.tebako`, and
  `TMPDIR` (plus `TEMP`/`TMP` on Windows) set to a per-target
  `<out>/tmp/<target>`. "The caches" below therefore mean the named
  directories UNDER the bench home: a cold run never evicts the host's
  real store, a developer's caches, or a sibling job's files, and the
  run needs no privilege to touch them. The wipe set:
  - `<bench-home>/.tebako` — the v2 store (runtimes, payloads,
    registries).
    Wiping it forces re-download + re-verification; that cost IS the
    cold metric for the v2 arms. (v2-managed only — v2-press fat
    packages carry their runtime and never touch the store; v1-exe
    never either.)
  - The v1 stack's extraction root, `<bench-tmp>/<target>/` (the v1
    memfs unpacks under its `TMPDIR` — observed 2026-08-25 as
    `<content-hash>/` plus `tebako-runtime-*` staging dirs): v1's
    analog of the store, wiped per-target for v1 cold runs so "cold"
    means first-boot on both stacks.
  - `<bench-home>/.metanorma` and `<bench-home>/.relaton` — the
    payload-side caches (fontist
    fonts, relaton bibliographic cache), present for BOTH stacks, wiped
    for every cold run of every target. Same paths both stacks: parity
    holds.
- **The cold flow per arm**: v2-managed = wipe → UNMEASURED
  `tebako install` (payload acquisition is excluded from the metric;
  install does not fetch the runtime) → measured compile run (the
  runtime download lands inside the measured span); v2-press = wipe →
  measured package run (the fat package carries the runtime exe but
  NOT the env image — §9 spike a — so the env-image download lands
  inside the measured span); v1-exe = wipe → measured exe run
  (re-extraction inside the span).
- **The v2-press wipe is scoped to the package's OWN runtime entry**
  (`runtimes/<entry>`, amended 2026-09-18 from the whole-`runtimes/`
  wording): a payload that spawns a second interpreter (metanorma's
  jing validation spawns java — the spawned-payload dependency) keeps
  that runtime's entry, because a spawn NEVER downloads — wiping it
  would make the cold run un-runnable by construction. The v2-managed
  cold wipe stays whole-store: its unmeasured re-install restores the
  spawned dependencies.
- Cold results are reported SEPARATELY as install/first-boot metrics
  and are never mixed into warm medians. `mode` on every run record is
  `"warm"` or `"cold"` (§6), and statistics are computed per mode.
- The wipe set is fixed by this spec, not by the suite: an ad-hoc
  per-suite wipe list would make cross-suite numbers incomparable.
  (If a payload-side cache outside the three named paths proves to
  matter — e.g. a legacy `~/.fontist` — it is added HERE by spec
  amendment, applied to every target alike.)

## 6. The result document (`results.json`)

One result file per triplet per run is the leg's artifact. JSON (the
results format is machine-written, machine-merged — the authored-YAML
rule covers authored documents; schemas are versioned JSON Schema per
invariant 6). Validated against
`schema/tebako-bench-result-v1.schema.json`; the schema and the crate's
serde model are cross-checked in unit tests.

```json
{"schema_version": 1, "suite": "metanorma-v1-vs-v2", "triplet": "linux-gnu-x86_64",
 "runner": {"runs_on": "ubuntu-24.04", "arch": "x86_64", "cpus": 4, "ram_bytes": 16777216000,
            "image_os": "ubuntu24", "image_version": "20261111.127"},
 "versions": {"tebako": "0.2.4", "runtime": "0.16.9-3.3.12", "payload": "1.16.9-3",
              "packed_mn": "v1.14.4 (metanorma-cli 1.14.4)", "image_format": "dwarfs"},
 "runs": [{"workload": "compile-small-iso", "target": "v2-shim", "mode": "warm",
           "iteration": 3, "status": "ok",
           "wall_s": 12.34, "cpu_user_s": 11.8, "cpu_sys_s": 0.4,
           "peak_rss_bytes": 123456789, "exit": 0}],
 "stats": [{"workload": "compile-small-iso", "target": "v2-shim", "mode": "warm", "n": 5,
            "median_wall_s": 12.3, "min_wall_s": 11.9, "max_wall_s": 13.1,
            "stdev_wall_s": 0.4, "mean_wall_s": 12.4,
            "median_cpu_s": 12.1, "median_peak_rss_bytes": 123000000}]}
```

Contract rules:

- **Run records** carry `status`:
  - `"ok"` — expectation met; all metric fields present.
  - `"failed"` — ran, expectation missed (exit mismatch, missing/empty
    output); `exit` and whatever metrics exist are present, `error`
    names the miss. Never enters statistics.
  - `"timeout"` — killed at `timeout_s`; `wall_s` ≈ timeout, other
    metrics absent. Never enters statistics.
  - `"unavailable"` — **the named-gap record**: the arm was never
    attempted on this triplet (no v1 asset, no published payload, a
    spike-proven platform incapacity). `reason` is mandatory and
    human-readable; `mode`/`iteration`/metrics are absent. A gap is
    explicit data — silent omission is a schema violation (invariant 9:
    named, never silent).
- **`runner` metadata is mandatory on every result** — `runs_on` (the
  GitHub runner label), `arch`, `cpus`, `ram_bytes`. Numbers without
  their environment are not numbers.
- **The runner image identity rides the runner block** (added
  2026-11-21, tebako#1071): `image_os` / `image_version`, read from the
  GH-hosted runner's `$ImageOS`/`$ImageVersion` (e.g. `ubuntu24` /
  `20261111.127`). Both are additive and absent off CI — a fleet move IS
  an image change, and the covenant witness's adjudication (§11.1) reads
  exactly this pair. The dashboard's per-triplet runner block and the
  report's `Runner:` line mirror them.
- **`versions`** records what actually ran — resolved versions, not
  requested ones (the runtime line resolves to `0.16.9-3.3.12`, the
  payload to `1.16.9-3`). `image_format` is the v2 arms' backend
  (`dwarfs` today; §9 spike b).
- **stats** are computed per (workload × target × mode) over `status:
  "ok"` runs only, and only when `n ≥ 1`; `stdev` is the sample
  standard deviation (n−1), absent when `n < 2`. An arm whose runs all
  failed has NO stats row — the failed run records tell the story.
- **`first_output_s`** (added 2026-11-21) — run records carry the
  seconds from spawn to the child's first output byte (§4), absent
  when the child never wrote; stats carry `median_first_output_s` over
  the cell's ok runs that produced output (absent when none did), and
  the dashboard mirrors it. Both fields are additive; older results
  and dashboards without them stay valid.

## 7. Statistical and reporting rules

- Defaults (the suite pins them): warmup 1, warm repetitions 5, cold
  repetitions 2, interleaved. Repetition counts below these are
  development shortcuts; CI runs use the suite values.
- Report median (headline), min, max, stdev, mean for wall; median CPU;
  median peak RSS. **min is the cross-noise-comparable figure** on
  shared runners (noise inflates, it does not deflate); the report
  labels it so.
- Speedup columns are computed against the suite's declared
  **baseline** (§2) on the same triplet × workload × mode; with no
  declared baseline the law stays "vs the v1-exe arm". A missing
  baseline arm (named gap) renders as "—", never as an invented
  ratio. The dashboard carries the baseline as a top-level
  `"baseline": {"target": ..., "label": ...}` block when the suite
  declares one (additive only; the `speedup_vs_v1` cell field name
  never changes — downstream consumers label the column from
  `baseline.label`).
- **The dashboard carries the paired per-iteration ratio** (added
  2026-11-21, tebako#1071): each cell's `paired_ratio_vs_baseline` is
  the median of the per-index ratios (the cell's iteration i ÷ the
  baseline arm's iteration i) over the iterations BOTH arms recorded
  ok. The §2/§10.3 interleave makes iteration i of both arms adjacent
  in time, so the per-index ratio cancels within-iteration fleet drift
  the ratio of medians would keep. Null when the cell has no baseline
  arm or no shared iteration (the on-system cold gap) — never a
  fabricated ratio. The covenant's fleet witness reads THIS published
  figure (§11.1), never a private recomputation.
- The report footer carries: the runner metadata block per triplet, the
  shared-runner noise caveat ("GitHub-hosted runners are shared,
  multi-tenant machines; treat differences under ~10% as noise and read
  min alongside median"), and the version-skew note (§1). Everywhere
  peak RSS renders (amended 2026-09-17) the footer annotates it as
  **file-backed-inclusive**: mmap'd image pages are reclaimable under
  memory pressure, so a tebako arm's RSS delta overstates its real
  memory cost. Suites with a declared non-v1 baseline additionally
  state the §10 method notes (the cold semantics of both arm kinds,
  the teardown construction, the on-system cold gap).
- One result file per triplet; the report merges N triplet files into
  one markdown document + one site-ingestible dashboard JSON. Merging
  never recomputes run-level data — stats are re-derived from the
  merged run records, so a hand-edited run record cannot smuggle a
  stale stat past the report.

## 8. The tool surface and its named errors

```text
tebako-bench run --suite <suite.yaml> --platforms <platforms.yaml>
                 --triplet <t> --out <dir> [--opt-in <workload-id>]...
tebako-bench report <results.json>... --md <report.md> --json <dashboard.json>
tebako-bench validate --kind suite|result <file>
```

Exit codes (the tool is not the product; its codes are the plain CLI
shape, never the spec 06/17 contract codes):

- `0` — success; for `validate`: the document is VALID.
- `1` — for `validate`: the document is INVALID (every violation listed
  on stderr, one per line, path-prefixed). For `run`/`report`: the
  benchmark or merge completed with every arm failed/unavailable (the
  artifacts still written — a red matrix is a deliverable, not a
  crash).
- `2` — operational error: unreadable/unparseable input, unknown
  `--kind`, schema/model disagreement, unimplemented surface (the
  run/report stubs before their slices land return exit 2 with a named
  "not implemented" error), I/O failure.

Errors are named on stderr (`tebako-bench: <what> [<detail>]`), one
line, never a bare exit (invariant 9).

`run` also takes `--repo-root <dir>` (default `.`): vendored source
paths and the java fixture directory resolve against it. The harness
canonicalizes it once at startup (an unresolvable root is a named
error) — children spawned with a different cwd never see a relative
root. Every path handed to a spawned child (argv, cwd, env) is
canonicalized in a child-safe spelling (amended 2026-09-18): on Windows
the canonical `\\?\` verbatim prefix is simplified away — child
toolchains reject it (java's `-cp` parser fails the classpath with
ClassNotFoundException, on BOTH arms alike).

`validate` checks the input against BOTH gates: the versioned JSON
Schema (structure) and the crate's serde model (the same shape the run
engine consumes) — a file passing one and failing the other is a bug
in the harness, and the cross-check unit tests exist to make that
impossible.

## 9. Spike evidence (2026-08-25, macos-arm64, macOS 14.1.1)

The slice-0 spikes this design rests on, executed before this spec
landed:

- **(a) Fat press works on macos-arm64 — with `--format dwarfs`, not
  the default.** `tebako press -r <metanorma-cli 1.16.9 app> -e main.rb
  -m fat --format dwarfs` (v0.2.4 release binary) produced a 393.8 MB
  fat package that boots and compiles the small ISO fixture to the full
  output set (exit 0). The DEFAULT press format (`--format limnifs`)
  fails at image build: the limnifs writer refuses the staged tree's
  symlink (`git-5.1.0/.claude/skills -> ../.github/skills`,
  "unsupported file type", exit 255). v2-fat CI legs therefore press
  (or bundle) with dwarfs until the limnifs writer grows symlink
  support AND the size ceiling lifts. **(Superseded 2026-09-29.)**
  limnifs-write 0.3.x stores symlinks (`add_symlink`; the writer's
  unsupported-type error now fires only on non-file/dir/link kinds)
  and the 0.3 format line lifted the size ceilings — the two blockers
  named here no longer stand.
- **(b) limnifs cannot carry the metanorma payload tree today.**
  `tfs mkimage --format limnifs` on the extracted 1.16.9 payload
  (29,846 files, 643 MB, zero symlinks) fails: the tree's metadata
  externalizes at **6,952,795 bytes** — the writer's inline threshold
  is 1 MiB − 24 KiB and the readers' hard ceiling is 1 MiB
  (`limnifs-core 0.2.61`'s `DEFAULT_INLINE_METADATA_MAX_BYTES`; the
  writer's `metadata_externalize_threshold` knob, limnifs#187, can
  raise the WRITE side but every published v0.16.x-era runtime reads
  with the default, so lifting it produces images the field cannot
  read). limnifs-write 0.2.61 (2026-08-24) is the newest published —
  upstream has NOT lifted the ceiling. Consequence: v2 arms report
  dwarfs-backend numbers for metanorma; a limnifs arm is a named gap
  until a small-payload suite or a lifted ceiling changes the facts.
  Never fake it. **(Resolved 2026-09-29.)** The 0.3 format line closed
  this: metanorma 1.17.0-3 ships all six payload slices as LimniFS —
  the 29,846-file tree included — magic-verified, mounted, and run by
  the 2026-09-29 fresh-store acceptance (compile through the spawned
  java edge green). The old-reader objection is void by the format
  flip itself: the 0.3 reader rejects pre-flip bytes at mount-open
  (limnifs#192), and the externalized-metadata form carries no 1 MiB
  reader ceiling on the 0.3 line. The limnifs arm is no longer a gap;
  v2 arms report limnifs-backend numbers for metanorma from this
  acceptance onward.
- **(c) packed-mn v1.14.4 `metanorma-darwin-arm64.tgz` is a
  single-member gzipped tar** (343.8 MB → one 355.4 MB Mach-O arm64
  executable, mode 0755, member name `metanorma-darwin-arm64`), sha256
  verified against its `.sha256.txt` (bare-hash format). **The v1 exe
  does not run on this machine**: exec → v1 runtime extracts its memfs
  to `$TMPDIR/<content-hash>/` → AMFI kills the process loading the
  extracted `nokogiri.bundle` (`cs_invalid_page ... final status
  0x23020200, denying page sending SIGKILL`, exit 137; reproduced with
  a fresh TMPDIR). Whether the `macos-14` CI runner behaves the same is
  an empirical question the leg answers; if it does, the v1 macOS arm
  becomes a named gap with this reason. The harness records the
  outcome; it does not work around it.

## 10. The runtime comparison suite — on-system vs tebako (added 2026-09-17)

The metanorma suite answers "v2 vs v1 at the user contract". The
**runtime suite** (`benchmarks/suite-runtime.yaml`, suite name
`runtime-on-system-vs-tebako`) answers the question underneath it:
**what does running an interpreter through the tebako runtime pair
cost, against the SAME interpreter version installed on the system?**
The public vocabulary is locked: the arms are **on-system** vs
**tebako** — never "raw"/"host" in any emitted artifact (target ids,
suite names, dashboard labels, reports).

### 10.1 The two arm kinds

| kind | What it is |
|------|-----------|
| `on-system` | The host toolchain binary (`program`, PATH-resolved), provisioned by the workflow's setup actions, version-pinned to EXACTLY the interpreter version inside the tebako runtime under test. Carries `version_probe` (argv, e.g. `["-v"]`) and `version_expect` (the version token both arms must report). |
| `runtime-exe` | The tebako runtime pair (interpreter exe + env `.tfs` image), fetched sha256-verified from the factory release named by `runtime: {repo, tag, lang_version}`, booted bare with `TEBAKO_RUNTIME_IMAGE` set and the workload argv handed to the interpreter (the spec 17 driver contract's no-image-spec form; ioread runs add one `--tebako-image` triple for the fixture image). |

The factories disagree on the windows interpreter asset spelling
(amended 2026-09-18): openjdk ships `<stem>.exe`, the ruby/python
factories ship the bare `<stem>` beside their `.dll`. The harness
probes the suffixed sidecar first; a 404 (asset absent) selects the
bare spelling — the sidecar that exists names the asset, never a
guessed rename. The store's cached exe keeps the factory spelling, so
the runtime-cache read-back probes both spellings likewise.

**The fair-comparison invariant** — the harness asserts version parity
at run time: it probes the on-system binary AND the tebako runtime exe
with the same `version_probe` argv, and both outputs must contain
`version_expect`. A mismatch makes BOTH arms of the pair a named skip
(`unavailable` with the reason naming both reported versions) — never
a silent comparison of skewed versions. Both probed lines are recorded
in the result's `versions.extra` map (additive; per-arm entries).

**The pairing law** — the two kinds pair by language suffix
(`on-system-<lang>` ↔ `tebako-<lang>`). A declared gap
(`runtime_gaps` in the platforms document) or an acquisition/probe
failure on one arm gaps the other with the reason named: a single-arm
measurement is not the comparison this suite exists for.

### 10.2 The workloads, per runtime

Five questions per runtime, all interpreter-invocation workloads
(source-less, `expect` on the exit status). **The workload→arm routing
law (amended 2026-09-18):** a workload id's prefix before the first `-`
names its language, and the workload runs on EXACTLY the
`on-system-<lang>`/`tebako-<lang>` pair — never on another language's
arms (a `ruby-boot` run against the python interpreter is noise, not
data). A workload whose prefix matches no declared pair (the metanorma
suite's `compile-*` ids) runs on every target:

- `<lang>-boot` — startup cost: the interpreter prints a constant and
  exits (`ruby -e`, `python3 -c`, `java -version`).
- `<lang>-fib` — steady-state penalty: a recursive fib compute loop
  (fib(37) ruby / fib(40) python / fib(47) java — amended 2026-11-08
  from fib(32) for all: at fib(32) the native arm finishes in
  30–300 ms and the tebako arm's fixed wrapper+mount+boot cost is the
  whole measurement, so the "steady-state" ratio measured the boot.
  The sized workloads run seconds natively; the boot amortizes and
  the ratio answers the compute path). Expect ≈1.00×; anything else
  is a bug signal.
- `<lang>-stdlib` — library-load path cost: a stdlib sweep
  (`require json/openssl/digest/socket`, `import
  json/ssl/sqlite3/hashlib`, the collections class) — the VFS-read
  question.
- `<lang>-ioread` — sequential read bandwidth: read the ~64 MiB
  fixture, 128 passes (amended 2026-11-08 from one pass — same
  amortization reason as `-fib`). The tebako arm reads it from INSIDE
  an image (the harness
  generates the fixture bytes in-process — a fixed-seed PRNG stream,
  so the dwarfs zstd blocks do real work — and builds the fixture
  image in-leg through the downloaded `tfs` tool, the dogfood rule;
  mounted at `/bench-fixture` via one `--tebako-image` triple; the
  `{fixture}` substitution resolves to the in-image path). The
  on-system arm reads the same bytes from the host path.
- `<lang>-mmap` — the POSIX map tier (spec 20 §10.3; added 2027-01-01):
  mmap the ~64 MiB fixture read-only and sweep it via the mapped view
  (python: the stdlib `mmap` module; added with the map tier it
  exercises). On a runtime image pressed with aligned extents the shim
  maps the image file directly; otherwise the read-and-fill
  (materialize) tier answers the identical bytes. `targets` excludes
  nothing: the on-system arm maps the host path, the tebako arm the
  in-image path (`{fixture}` as for `-ioread`). The covenant 2.0 axis
  `mmap-heavy.read.ratio` is PLANNED (`benchmarks/covenant.yaml` §11.1.3)
  — no bound is declared until a fleet leg measures the cell: the
  workload records the reading, the bound is a measured decision.
- `<lang>-statloop` — metadata latency: walk + stat the runtime's own
  tree, repeated (10 walks ruby / 50 python / 30 java — amended
  2026-11-08 from one walk, same amortization reason) (ruby: the gem
  tree; python: the stdlib dir; java: the
  runtime's `java.home` tree). The script introspects its own tree
  root, so the SAME argv serves both arms — per-op VFS/FlatBuffers
  dispatch vs kernel path resolution, in-process, no FUSE round-trip
  is the claim this number proves.

Java's classes (`Fib`, `Collections`, `IoRead`, `TreeWalk`) are
vendored sources compiled ONCE in-leg with the on-system `javac`
(the `compile_classes` field on the on-system target); the same
`.class` files run on both JVMs from the host path (`{classes}`).
Compilation failure gaps both java arms with the reason named.

### 10.3 Cold, warm, teardown

- **Warm** arms interleave A/B across all targets per iteration (the
  §2 `interleave: true` law); drift cancels.
- **Cold** per the §5 wipe discipline, adapted to the arm kinds: the
  tebako arm wipes the hermetic bench home's store + its per-target
  TMPDIR, so the measured run pays the driver's first mount and cache
  rebuild — the one-time, user-visible first-boot cost. (The runtime
  pair's own download + sha256 verify happens at acquisition in this
  suite — the measured program is the runtime exe itself, and a
  downloader cannot be inside its own measured span. The metanorma
  suite's `v2-managed` arm carries the download-in-span cold story.)
  The on-system arm has NO cold story: package-manager/provisioning
  install time is not tebako's comparison. Its cold cell is a declared
  named gap (`unavailable` with the mode scoped to `cold`), rendered
  "—", never a fabricated number.
- **Teardown is measured, not asserted (amended 2026-11-21).** A no-op
  run's wall clock is boot+teardown by construction, and the sampler's
  first-output stamp (§4) splits it: the cell's median wall minus its
  median first-output is the exit tail a finished dispatch shows, and
  the covenant's `teardown.exit_seconds` cell budgets exactly that
  (§11.1's `teardown-delta` shape). The design claim stands — the
  in-process VFS dies with the process; no unmount ceremony, no FUSE
  thread join — and is now gated, not just stated: if a measured exit
  ever shows a tail, THAT is the regression the covenant trips on.

### 10.4 The declared gaps

- python on windows-ucrt64: the tebako arm is a declared named gap
  (`runtime_gaps` in the platforms document) until the runtime's
  windows tier ships.
- java measures only where the openjdk factory ships a runtime
  (acquisition failure on the other triplets is the named gap, with
  the missing asset named in the reason).
- The musl legs provision the on-system toolchains on the HOST (the
  setup actions cannot run inside the alpine container) and run the
  runtime suite on the host; the static musl runtime exes execute
  there unchanged. The metanorma suite keeps its containerized shape.

### 10.5 The lazy arm — spec 39 §10's flip data (added 2026-10-01)

The **lazy suite** (`benchmarks/suite-lazy.yaml`, suite name
`runtime-lazy-vs-eager`) answers the default-flip question of spec 39
§10: what does a LAZY_SEEDING first boot cost against the ordinary
whole-image mount — per workload, cold and warm, the touch-everything
pathology included. One new arm kind:

| kind | What it is |
|------|-----------|
| `runtime-exe-lazy` | The same runtime pair as `runtime-exe` (same `runtime:` ref), staged as a LAZY_SEEDING store entry: the exe present, the env image ABSENT, the spec 39 §4 seed descriptor written with its `source` naming the harness's in-process loopback Range fixture (the spec 38 §8 carve-out — a plain-HTTP `127.0.0.1` server serving the acquired image bytes and its in-leg-generated blksum sidecar). The measured child boots the ordinary spec 17 handoff (`TEBAKO_RUNTIME_IMAGE` names the absent image; the driver state-detects the seeding entry) — no opt-in env rides the run. |

- **The arms are eager vs lazy, named outside the §10.1 pairing law**:
  target ids `eager-<lang>` (a plain `runtime-exe`) and `lazy-<lang>`
  carry no `on-system-`/`tebako-` prefix, so the pairing/probe machinery
  does not engage (the two arms are byte-identical pairs by
  construction — the probe would compare a runtime against itself).
  Workload ids carry NO language prefix (`boot`, `fib`, `ioread`,
  `treewalk`), so the §10.2 routing law runs every workload on every
  target. The suite's `baseline:` is the eager arm — the report's
  speedup column IS the flip number.
- **Cold reseeds the entry.** The §5 wipe discipline for the lazy arm
  removes the block cache and any sealed image, then restores the seed
  descriptor from the pristine copy staged at acquisition: every cold
  cell pays the on-demand seeding boot from an empty entry, the seal
  thread's between-runs progress never leaking into a measured cell.
- **The pathology arm is a workload, not a mode.** `treewalk` reads
  EVERY file of the runtime's own tree (the touch-everything worst
  case of spec 39 §10); its lazy-arm wall time bounded against the
  eager arm's is the no-regression-class evidence, and the fetched-byte
  bound (≤ eager bytes + one sidecar + per-group overhead) is asserted
  in the byte-source contract tier, not here.
- **The pair's download stays acquisition** (§10.3's rule): both arms
  boot staged pairs. The loopback fixture keeps WAN variance out of
  the machinery measurement; the full-matrix numbers against factory
  releases that serve the sidecar natively are the bench-runner's
  legs (spec 39 §10's rule needs every tier-1 platform before the
  default flips).
- **`boot-bytes` — the lazy arm's byte axis (added 2027-01-01,
  tebako#1438).** First-response is a wall reading; the byte axis it
  rides is `boot-bytes`: the bytes the boot phase fetched from the
  wire before the interpreter's first output, the number spec 39
  §4.1's boot-set arm exists to shrink. The measure is produced by the
  runtime itself, not recomputed by the harness: the driver emits one
  trace `prefetch` event per lazy mount open whose `boot_bytes` detail
  is the lazy byte source's wire-byte counter sampled at the mount,
  after the mount open and BEFORE the background seal thread starts and
  the interpreter's first read (spec 17 §2.5, spec 25's op table). So
  the lazy arm's cell takes `TEBAKO_TRACE=<run cell>/trace.jsonl` on
  the measured child and reads that event's `boot_bytes` — the fixture
  server's own byte counter stays the independent cross-check (§10.5's
  existing lazy arms already count served bytes). The same event
  carries the burst's own account (`groups`, `cached`, `seeded`,
  `failed`, `bytes`, `concurrency`), so one cell can also state how
  much of the boot set a runtime release's `startup:` list actually
  covered. The cell's comparison is the spec 39 §4.1 acceptance pair:
  the same payload with a `startup:` list against the same payload
  without one (cold, remote-mounted) — the boot-set arm must cut
  `boot-bytes` and first-response by ≥ 50%. **The harness wiring is a
  follow-up**: `runtime-exe-lazy` stages a seed descriptor whose
  `startup` list is empty today (the descriptor the product's own
  loaders write from a release card — no factory emits `image.startup`
  yet, spec 39 §4.1's factory-side leg), so the cell has its
  measurement channel and its definition here, and takes numbers only
  once a runtime release (or the suite's staged copy) carries a boot
  set. The covenant 2.0 row `boot-bytes.lazy.median` is PLANNED
  (§11.1.3) until then — a named gap, never an invented number.

### 10.6 The materialize cell's arms — the spawn edge and the extraction arm (added 2026-11-21)

The covenant's `teardown.materialize_vs_extract` cell needs two numbers
no pair arm produces: what v2 pays to make an in-image executable
runnable (the mount plus the exec-cache materialize), and what
unpack-everything pays (the whole-image extraction). One new arm kind
and one new workload supply them:

| kind | What it is |
|------|-----------|
| `tfs-extract` | Whole-image extraction, timed like any other target: the measured program is the release's `tfs` tool and every run is `tfs extract -q -d <run cell>/extracted <image>` — the workload's argv is ignored BY KIND CONTRACT (the extraction is the workload). Carries `runtime` exactly like `runtime-exe` and shares the pair's acquisition (the assets are content-named; one download per leg per release). Cold is cold-by-construction (every run extracts into a fresh cell), so the §5 wipe is the common payload caches only. |

- **The spawn edge is a workload, not an arm.** `ruby-spawn` runs
  `system({"PATH"=>"/usr/bin:/bin"}, "gem", "--version")` on the
  `tebako-ruby` arm: the env image's `/bin/*` entries are scripts with
  dead shebangs, and the PATH pin removes the host's gem from the
  running, so resolution can ONLY succeed inside the runtime image —
  the measured span pays the driver's mount plus the exec-cache
  materialization of the gem script. The workload's allowlist is
  `[tebako-ruby, extract-ruby]` (§2's routing amendment): the
  on-system arm is deliberately out — the CI runner's ruby gems live
  in setup-ruby's gem home, not /usr/bin, so the pinned PATH would
  fail that leg for a reason outside the comparison.
- **Ruby only, by construction.** Java's runtime home materializes the
  whole tree per boot, so its ratio would red by construction (the
  cell would measure java's design, not v2's), and python's image
  ships no in-image executables to spawn. The cell's source therefore
  selects `-spawn` and divides by the `extract-` arm through §11.1's
  baseline override — the harness's extraction arm, never the
  dashboard's declared baseline.

## 11. Publication: bench-history, the latest mirrors, and the trend feed (added 2026-09-17)

The `benchmark.yml` fan-in publishes on release runs AND on
`workflow_dispatch` runs (dispatch included so the first real numbers
publish without waiting for a release):

- **Per-run entry** — `<tag>/` (release) or `run-<run-id>/` (dispatch)
  on the `bench-history` branch carries both dashboards
  (`dashboard.json`, `dashboard-runtime.json`) and both markdown
  reports.
- **`latest/` mirrors** — the same four files under `latest/`,
  overwritten every run: the website's stable feed URLs.
- **`latest/trend.json`** — the release-over-release series the
  website's trend section renders, maintained by
  `tebako-bench trend` (a fan-in subcommand, never a workflow-side
  script): flat cell records, one per measured cell of the run's
  dashboards, appended over the previous `latest/trend.json`,
  deduplicated per (release × suite × triplet × workload × target ×
  mode) with the new row winning, capped at the last 20 releases:

  ```json
  {"generated_by": "tebako-bench trend", "cells": [
    {"release": "v2.8.8", "date": "2026-09-17", "suite": "runtime-on-system-vs-tebako",
     "triplet": "macos-arm64", "workload": "ruby-boot", "target": "tebako-ruby",
     "mode": "warm", "median_wall_s": 0.42, "ratio_vs_baseline": 2.10}
  ]}
  ```

  `ratio_vs_baseline` is THIS median ÷ the baseline median on the same
  triplet × workload × mode — the OVERHEAD shape: 1.00 = parity, >1 =
  tebako overhead, <1 = tebako faster. (The dashboard cell's
  `speedup_vs_v1` is its reciprocal; both conventions are pinned here
  and the website derives from the medians, so the two never
  disagree.) A cell with no baseline arm carries
  `ratio_vs_baseline: null`.

  Each cell additionally carries (added 2026-11-21, tebako#1071, both
  additive — entries published before the fleet witness landed lack
  them, and the witness's rolling reads skip those):
  `median_peak_rss_bytes` (the rss-measure witness's history input) and
  `image_os` / `image_version` (the leg's runner image identity,
  mirrored from the dashboard's runner block — the image-changed
  observation compares them against the run's own).
- **The website wake-up** — after pushing bench-history the fan-in
  fires `repository_dispatch` with `event_type=bench-update` to
  tebako.org, authenticated by the org's CI PAT secret. The PAT being
  absent or under-scoped falls back to the run's GITHUB_TOKEN and the
  dispatch fails SOFT (a warning, never a red fan-in) — the site also
  rebuilds nightly, so a missed wake-up costs hours, not data.

### 11.1 The covenant arm: the cell's source, the producer, and the gate (added 2026-11-08)

The covenant (`benchmarks/covenant.yaml`) is the budget's home; this
subsection is the grammar that ties a cell to the run that produces it.
The machine-readable schema is `docs/spec/schemas/covenant.yaml`
(`schema: covenant`, version 1): the authored covenant cells, the
produced metrics document with its fleet witness, and the verdict
document. `crates/tebako-bench/tests/covenant_schema.rs` pins the
enums/constants to `crates/tebako-bench/src/covenant.rs` and exercises
accept/reject fixtures.
Every cell carries a `source:` block (amended 2026-11-21 — at the
covenant's landing the cells the suites did not yet produce carried
none):

```yaml
- id: first-response.cold.median
  bound: 1.5
  comparison: le
  unit: ratio-to-native
  source:
    workloads: ["-boot"]   # a dashboard cell matches when its workload id ENDS WITH one of these
    target: "tebako-"      # the arm's target prefix (the baseline arm is the dashboard's declared baseline, never re-declared here)
    # baseline: "extract-" # optional (2026-11-21): ratio/speedup divide by the cell matching this prefix instead — the materialize cell's extraction arm
    mode: cold             # cold | warm
    measure: wall          # wall (median_wall_s) | rss (median_peak_rss_bytes)
    shape: ratio           # ratio (cell ÷ baseline) | speedup (baseline ÷ cell) | absolute | teardown-delta (2026-11-21: the cell's median wall − its median first-output) | first-output (2026-12-02: the median first-output stamp itself)
    aggregate: worst       # worst-of across the selected cells: the max for a `le` bound, the min for a `ge`
```

- **The producer is `tebako-bench report --metrics <out>`** (reading the
  run's own dashboard, so the gate judges the published statistic, never
  a private recomputation): each sourced cell derives from the dashboard
  cells the source selects, per the shape, aggregated worst-of. A cell
  whose source selects nothing, or whose ratio/speedup shape finds no
  baseline arm for a selected cell, produces NOTHING for that cell — the
  covenant reports it `absent` (the named coverage gap, never an
  invented number and never a false red).
- **Every cell carries a `source:` (amended 2026-11-21).** The four
  cells that answered `absent` at the covenant's landing are sourced
  now: the author loop reads the metanorma suite's `v2-tools` arm
  (below), the teardown cells read the runtime suite's boot and spawn
  legs (§10.3, §10.6). A sourced cell that selects nothing in a run
  still answers `absent` — the gap moves from "no source exists" to
  "no data arrived", which is the truth.
- **The author loop's arm (added 2026-11-21).** The `v2-tools` target
  kind stages the release's `tebako` CLI, registers the target's
  `registries`, and runs ONE priming press of the arm's press workload
  at acquisition — the default-runtime resolution and download land
  there (tebako#895's chain), outside every measured span, so the
  matrix stays offline. The pressed package (`targets/<id>/app<suffix>`)
  is the arm's measured program for its exec workloads
  (`author-first-run`, empty argv — the package boots bare); the press
  workload (`author-repress`) re-presses the vendored fixture project
  per measured run, from the run cell, `{package}` substituting the
  cell's output path. The arm has NO cold story: a cold press would
  re-resolve the runtime (a download) inside the measured span, so the
  cold cell is a named gap and the cells' semantics are warm
  executions on a warm store.
- **Two shape additions (added 2026-11-21).** `teardown-delta` — the
  cell's median wall minus its median first-output, the exit tail on
  the same dashboard cell; it rides `measure: wall` only and divides
  by nothing, so it takes no baseline (a cell whose runs produced no
  output contributes nothing). And `source.baseline` — an override
  prefix for ratio/speedup cells whose baseline is NOT the dashboard's
  declared one (the materialize cell divides `tebako-` by the
  harness's `extract-` arm): exact target id first, then prefix, on
  the same triplet × workload × mode.
- **A third shape (added 2026-12-02, tebako#1167).** `first-output` —
  the cell's median first-output stamp itself: the dispatch-to-entry
  span a user waits through, before the workload's own work and the
  exit tail (the wall-reading shapes' span). The boot-to-entry cells
  ride it on the runtime suite's `-boot` legs. It rides `measure:
  wall` only and divides by nothing — same rules as `teardown-delta`,
  and the same no-output-means-no-contribution rule.
- **The interpreter-workload axes are covenant cells (added
  2026-12-02, tebako#1167).** Three user-facing axes complete the
  coverage of the suites' interpreter workloads: `boot-to-entry.*`
  (the `-boot` legs' first-output stamp, cold and warm), `compile.*`
  (the metanorma suite's compile workloads, warm, v2 against the
  frozen v1 baseline — parity is the bound), and
  `mounted-vs-native.*` (the `-stdlib` legs' wall ratio, the load
  path's mounted tax). Every interpreter workload the suites measure
  now feeds at least one gated cell.
- **Planned rows (added 2027-01, tebako#1439; covenant schema MINOR
  1).** The authored covenant carries an additive top-level `planned:`
  list — budgets the covenant owes but has not calibrated. A planned row
  carries no `bound` and no `comparison`: `acceptance` is the target as
  prose (the issue's goal, never a measured number) and `source` is the
  dashboard row the bench leg will produce (the gated cell's source
  grammar and rules; omitted when the producer channel is not a
  dashboard selection — the boot-bytes trace event, the update-bytes
  press leg, the store-size journal — with the channel named in `note`).
  The evaluator skips the list — a planned row can never pass, trip or
  be silently satisfied — and ids share one namespace with gated cells
  (a collision is refused by name). The row moves into `cells:` with a
  calibrated bound when its first fleet reading lands. The per-runtime
  `first-response.cold.median.<engine>` rows for the precompiled
  interpreter state arc (tebako#1439; spec 17 §2.2b) are PLANNED today,
  shaped to covenant 2.0's parity predicate (§11.1.3): each records the
  ≤ 1.25×-native target alongside the issue's own goal (the cold JVM
  row: ≤ 0.8 s from the 1.44 s baseline) as TO BE CALIBRATED — the
  factory bench-leg measurement sets the bound; the node and dotnet rows
  become selectable once their runtime-suite targets land. Covenant 2.0
  adds the unmeasured axes' rows here too (`boot-bytes.lazy.median`,
  `concurrency.scaling16.ratio`, `update-bytes.delta.share`,
  `store-size.store.bytes`, `mmap-heavy.read.ratio` — §11.1.3).
- **The gate is `tebako-bench covenant`** (the evaluator, §11's
  vocabulary) against the produced metrics: `over` fails the release,
  `absent` is reported and does not. The tripwire is
  `TEBAKO_BENCH_INJECT=<cell-or-axis>:<factor>` — a covenant that cannot
  be tripped on purpose is not a gate. The 10% regression proof is an
  integration test over the authored covenant
  (`crates/tebako-bench/tests/covenant_injection.rs`): a reading at each
  raised / new bound passes and a 10% regression — factor `0.90` on a
  `ge` throughput cell, `1.10` on a `le` cost cell — trips exactly that
  axis (§11.1.3). The same mechanism rides the dispatch input
  (`workflow_dispatch` `inject`, e.g. `steady:0.9` or
  `first-response.cold:1.10`).
- **The release reads the verdict it dispatched (added 2026-11-09).**
  The fan-in's "Gate on the covenant" step turns the benchmark run red
  on a trip; release.yml's `covenant-gate` job then carries that verdict
  into the RELEASE pipeline's own conclusion — it polls the dispatched
  run (finalize records its id as the `bench_run_id` output), reads the
  gate step's conclusion, and fails the release pipeline on a `fail`
  verdict. The assets are already published when this resolves, so the
  red is the alarm and the record, not a recall (published assets are
  immutable). A bench run whose gate step never concluded is not a pass.
  The verdict JSON survives the trip: the fan-in's report-bundle
  artifact uploads with `if: always()` and the gate job prints it.
- **The shape follows the cost structure (amended 2026-11-08, the
  red-by-construction lesson of run 42456544287).** A ratio/speedup
  cell is honest only when the workload runs long enough that the fixed
  wrapper+mount+boot cost amortizes (the steady-state and filesystem
  cells — the workloads are sized for it, §10.2). A fixed-cost budget
  is stated `absolute`: first-response (a boot the user feels once —
  a ratio against an 11 ms native `print(1)` measured the baseline's
  smallness, 29x of nothing) and the resident-set peak (the mount
  machinery is a fixed cost; a ratio against an 11 MB native
  interpreter reads 11x by construction). Absolute bounds carry cited
  headroom over the measured worst leg so runner noise never trips
  them — they trip on regressions. Covenant 2.0 (tebako#1448) adds the
  parity reading alongside the absolute cap: the first-response pair is
  also a ≤ 1.25×-native ratio per runtime class (each leg divides by
  the same runtime's native interpreter on the same host), while the
  absolute cells stay as the fail-safe wall caps (§11.1.3).
- **Two cells never select the same dashboard cells in the same
  shape** — a duplicated measurement is a taxonomy bug, not double
  coverage (`filesystem.read.throughput` was `steady.io.throughput`'s
  exact duplicate and was removed in the same amendment).

#### 11.1.1 The fleet witness: `native_drift`, `pair_delta`, and the trip classification (added 2026-11-21, tebako#1071)

A breached cell used to start an archaeology dig (the tebako#1067
adjudication took three runs and a manual runner-image-history dig).
The covenant now carries the dig's inputs in the artifact. Two facts
make it mechanical: the paired interleave (§2 `interleave: true` —
iteration i of both arms of a comparison pair runs adjacently, pinned
by the engine's unit tests) and the bench-history trend feed (§11),
which the fan-in fetches BEFORE the merge step and hands to the
producer as `tebako-bench report --history <trend.json>` — the
previously published feed, never the run's own (the append happens
after the gate).

**The producer attaches a witness to every sourced cell's metrics
entry** (the MetricsFile's additive `witness` map, keyed by cell id —
the merge law is the metrics map's own: later wins). The witness
records:

- the leg the worst-of aggregate KEPT (triplet × workload × target ×
  mode) — the leg that trips the gate;
- `reference` — the cell's baseline arm (the `source.baseline`
  override when declared, else the dashboard's declared baseline): the
  native on-system arm for every comparison cell of the runtime suite;
- `native_drift` — the reference arm's current median ÷ its rolling
  median over the last ≤ **8** published entries for that leg
  (`WITNESS_WINDOW`), in the cell's own measure (wall; rss rides the
  trend feed's `median_peak_rss_bytes`);
- `pair_delta` — the current paired ratio (the dashboard's
  `paired_ratio_vs_baseline` — the published per-index figure, never a
  private recomputation; falling back to the ratio of medians on a
  dashboard that predates the field) ÷ ITS rolling median over the same
  window (the feed's `ratio_vs_baseline`);
- `image_os` / `image_version` — the leg's runner image identity (§6),
  and `image_changed` — whether it differs from the newest history
  entry carrying one for the same suite × triplet.

Both drift numbers are ratios against the cell's own history: 1.00 =
flat. A rolling median requires ≥ **3** qualifying published entries
(`WITNESS_MIN_HISTORY`); the trend feed's 20-release cap bounds the
window. Every degradation is an explicit `null` with the reason in
`note` — a missing feed ("no history feed"), a thin history ("history
too thin … N published entries"), an absent reference arm, a zero
rolling median — never a silent hole (invariant 9).

**The verdict artifact gains, per cell, `native_drift`, `pair_delta`,
and the full `witness` record** (the pass cells too — the witness is
the record, not the alarm). The witness also counts the kept leg's own
published entries (`history_entries`, additive 2026-11-26) — the
first-calibration rule's structured input. When a cell trips (`over`),
the evaluator classifies it: first the history count, then the two
drift numbers against the tolerance band `WITNESS_TOLERANCE = 1.30` (a
drift or delta inside [1/1.30, 1.30] is FLAT, outside is MOVED — set
from the healthy fleet's observed spread, which reaches ×1.27 on the
native statloop legs and ×1.19 on the published pair ratios,
bench-history through 2026-11-15):

| history | native_drift | pair_delta | class | reading |
|---|---|---|---|---|
| 0 published entries for the cell's leg | — | — | `mechanical` | the cell's first fleet measurement: the bound was authored before fleet numbers and this run IS the calibration it awaited — adjudicate the bound, not the product (v2.8.85's `teardown.materialize_vs_extract` and `author-loop.repress.median` trips landed here) |
| ≥ 1 | MOVED | flat | `fleet-move` | both arms rode the same shift — a runner image/infra move, not a regression |
| ≥ 1 | flat | MOVED | `regression` | the tebako arm moved against a flat native arm |
| ≥ 1 | MOVED | MOVED | `ambiguous` | both arms moved divergently — adjudicate (the witness names the leg and its image; #1067's own shape lands here: ×0.59 native, ×2.24 pair) |
| ≥ 1 | flat | flat | `mechanical` | the bound, not the pair, moved — a tight or miscalibrated bound inside the pair's healthy band; adjudicate the bound |

A trip whose witness degraded with history on record (null drifts on
1–2 published entries, a missing feed, an absent reference arm) carries
NO class — the gate says "unclassified" and the note says why. The
covenant report text prints, under every OVER line, the witness line
(leg, both drifts, the image identity with the changed-vs-history
observation) and the class sentence; the fan-in's "Gate on the
covenant" step and release.yml's covenant-gate print the same per-trip
lines from the verdict JSON.

**The release-side gate's pass/fail law is class-aware (2026-12-07
amendment, tebako#1203).** An `over` cell fails the release only when
its witness implicates the product: `regression` (the tebako arm moved
against a flat native arm), `ambiguous` (both arms moved divergently —
a human adjudicates), and the unclassifiable trip (a degraded witness
proves nothing, so it fails closed). A `fleet-move` passes with note —
the pair delta stayed flat while both arms rode the same infra shift,
and the on-system arm runs no tebako code, so no product change can
move the pair in lockstep; infra drift must not red a release whose
product did not regress (v2.8.92's macos-x86_64 java-boot trip, run
47647503470). A `mechanical` trip passes with note — either the bound
sits inside the pair's healthy band (bound debt: adjudicate the bound,
not the product) or the leg carries zero published entries, in which
case the tripping run IS the cell's first fleet calibration and seeds
its baseline rather than red-ing the release that happened to run
first (v2.8.92's zero-history java-boot cells). The cell still reports
`over` with its class and witness — the note is loud; only the gate's
verdict softens. The pre-amendment law ("over fails, the class is the
reading, never a pardon") held through v2.8.92; v2.8.93's release was
the last adjudicated under it.

#### 11.1.2 The update-bytes axis (recorded, NOT committed — tebako#1445; covenant 2.0 planned row, tebako#1448)

There is no enforced covenant cell for the bytes an update transfers:
the image delta (spec 55) measures its transfer share inside its own
acceptance test (`crates/tebako-cli/tests/image_delta.rs` — the delta
directory's bytes over the new image's bytes, asserted ≤ 20 % for a
small update and printed by the test), not on the bench fleet. Covenant
2.0 records the axis as the PLANNED row `update-bytes.delta.share`
(§11.1.3) with the ≤ 20 % acceptance as prose — it carries no bound and
never gates. A `tebako-bench` producer for the axis would need a press
leg that emits a delta from the previous pressed artifact (spec 55 §5's
`--incremental-from`) and a suite workload naming it; until both exist
the axis is a named gap, never an invented number (invariant 9). The
`author-loop.repress.*` cells above measure the press wall-clock only —
that leg's packing reuse is recorded in spec 55 §7, not shipped.

#### 11.1.3 Covenant 2.0 — parity bounds and the new axes (added 2027-01-02, tebako#1448)

The covenant's first bounds were regression floors with headroom (steady
CPU ≥ 0.35×, IO ≥ 0.20×, first-response ≤ 3.0 s). Covenant 2.0 publishes
**parity** as the bound and adds the axes users feel now. The bounds live
in `benchmarks/covenant.yaml` only — the authored document is the ONE
owner of every bound (invariant 10): the evaluator (`covenant.rs`) holds
no bound constants (its only numeric constants are the witness's window,
minimum history and tolerance band), and the schema card records
`declaration.bounds_owner`.

**The raised bounds.**

| cell | covenant 1 | covenant 2.0 | reading |
|---|---|---|---|
| `steady.cpu.throughput` | `ge` 0.35 | `ge` **0.85** ratio-to-native | a CPU-bound workload (the `-fib` legs) keeps ≥ 0.85× the native interpreter's throughput |
| `steady.io.throughput` | `ge` 0.20 | `ge` **0.7** ratio-to-native | the `-ioread` legs keep ≥ 0.7× native (spec 27 §14's ≥ 0.8× quiet-runner expectation; covenant 2.0 sets the published bound at 0.7) |
| `first-response.cold.ratio` | — (new) | `le` **1.25** ratio-to-native | cold first output ≤ 1.25× the same runtime's native interpreter, per runtime class, worst leg |
| `first-response.warm.ratio` | — (new) | `le` **1.25** ratio-to-native | warm first output ≤ 1.25× the same runtime's native interpreter, per runtime class, worst leg |

**The fail-safe caps stay.** The absolute cells are the max wall / max
bytes guards and are unchanged: `first-response.cold.median` and
`first-response.warm.median` (≤ 3.0 s), `boot-to-entry.cold.median` /
`boot-to-entry.warm.median` (≤ 3.0 s, the first-output stamp),
`memory.rss.peak` (≤ 671,088,640 bytes = 640 MiB), `teardown.exit_seconds`
(≤ 0.5 s), `author-loop.repress.median` (≤ 8.5 s) and
`author-loop.first_run.median` (≤ 2.5 s). The first-response ratio cells
are a different shape (ratio, not absolute) on the same dashboard cells,
so §11.1's no-duplicate rule holds.

**How a trip on a raised bound reads.** Covenant 2.0 raises the published
target without changing the verdict law (§11.1.1): a cell that trips
carries its class. The pre-wave readings (measured worst 0.84 CPU, 0.30
IO; the warm first-response ratio ~13× against a native `print(1)`) are
bound debt — neither arm moved, so the trip classifies `mechanical` and
passes with note: the bound is the target the wave's producers (the
decompressed-block cache spec 20 §9, the lock-free mount-prefix fast path
tebako#1447, the boot-set tebako#1438, the precompiled interpreter state
tebako#1439, the map tier tebako#1443, the path index spec 20 §10) are
measured against. A tebako arm that moves against a flat native arm
classifies `regression` and fails the release. The cold ratio answers
`absent` where the runtime suite declares the on-system cold arm a named
gap (§10.3) — never an invented ratio; the cold absolute cap carries
that arc until the per-runtime rows activate.

**The new axes — gated or PLANNED.** The rule: a row is a gated cell only
when the suite's producer supplies a measured baseline the judge
compares; otherwise it is a `planned:` row (schema MINOR 1, §11.1) whose
`acceptance` is the target as prose and whose named gap says what is
missing.

| axis | row id | state | producer | named gap / acceptance |
|---|---|---|---|---|
| concurrency, 16-way (A10) | `concurrency.statloop16.median` | **gated** (tebako#1447) | `ruby-statloop16` / `python-statloop16` on both arms → the dashboard ratio over `-statloop16` | java has no 16-thread workload; first-calibration bound (26.0, the single-way class) |
| concurrency scaling (A10) | `concurrency.scaling16.ratio` | PLANNED | 16-way ≥ 8× single-way on the same target × triplet × mode | no shape divides two workloads; a `scaling` shape is the follow-up (§11.3) |
| boot-bytes (A1) | `boot-bytes.lazy.median` | PLANNED | the lazy-boot journal record (`boot_bytes=<n>`, `crates/tfs/src/journal.rs`) and the trace `prefetch` event (spec 39 §4.1); no dashboard source | the tebako-bench producer reading the trace event and the lazy suite staging a `startup:` list (§10.5); acceptance: the boot set cuts boot-bytes and first-response ≥ 50 % |
| update-bytes (A8) | `update-bytes.delta.share` | PLANNED | a press leg emitting a delta from the previous pressed artifact (spec 55 §5 `--incremental-from`); no dashboard source | acceptance: delta share ≤ 20 % for a small update; asserted today only in the spec-55 fixture test (§11.1.2) |
| store-size (#1449) | `store-size.store.bytes` | PLANNED | the `store.max_size` budget's `tebako cache evict --dry-run` plan and the store-evict journal (spec 05 §3.2); no dashboard source | no bench workload measures the store; acceptance: resident bytes within the budget, pins and newest versions never evicted |
| mmap-heavy (A6) | `mmap-heavy.read.ratio` | PLANNED, with source (`-mmap`, `tebako-`, warm, ratio) | the `python-mmap` workload on both arms (spec 20 §10.3, tebako#1443) | no fleet reading yet; the first calibrates the bound (acceptance: steady.io parity class, ratio ≤ 1/0.7 ≈ 1.43×) |
| per-runtime first-response | `first-response.cold.median.{java,python,ruby,node,dotnet}` | PLANNED (tebako#1439) | the runtime suite's `-boot` legs (`tebako-java`, `tebako-python`, `tebako-ruby`); node/dotnet have no suite target yet | covenant 2.0 shape: `acceptance` records ≤ 1.25× the native interpreter's first response plus the #1439 goal (java: ≤ 0.8 s from 1.44 s) — no number is invented |

**The injection proof.** `TEBAKO_BENCH_INJECT=<cell-or-axis>:<factor>`
multiplies the matching cells' measured values before comparison, and a
10% regression is the proof: factor `0.90` for a `ge` throughput cell
(`steady.cpu.throughput`, `steady.io.throughput`), `1.10` for a `le`
cost/ratio cell (`first-response.cold.ratio`,
`first-response.warm.ratio`, `concurrency.statloop16.median`).
`crates/tebako-bench/tests/covenant_injection.rs` loads the authored
covenant, feeds a reading AT each bound (passes) and the 10% injection
(trips exactly that axis, verdict `fail`);
`covenant.rs`'s unit test pins both directions on a fixture. The CI
path is the same mechanism through `benchmark.yml`'s dispatch input
`inject` (e.g. `steady:0.9` or `first-response.cold:1.10`).

### 11.2 The boot waterfall attribution and the shim on/off differential (added 2027-01-01, tebako#1446)

The steady-state covenant cells pass without attributing the residual
gap (tebako#1446: steady CPU 0.66× native, IO 0.36×). The waterfall
(spec 25 §9) supplies the attribution: `tebako trace run --timing`
produces a `waterfall_schema: 1` JSON artifact plus a Chrome-trace
artifact, and `tebako trace explain --timing` names the slowest phase
and the top paths/blocks.

- **Publication.** The timeline artifact for the existing
  first-response workload (`*-boot`, the same leg the covenant's
  `first-response.*` / `boot-to-entry.*` cells read) is published
  beside the bench run's dashboards (the fan-in's report bundle) so a
  covenant trip can be adjudicated against the same run's phase table.
  The artifact is the `waterfall.json` produced by the benchmark step;
  the Chrome-trace sibling is the `waterfall.chrome-trace.json`.
- **Attribution is a precondition for tuning.** A steady-state or IO
  optimisation lands only after its target phase is named in the
  waterfall for the first-response workload; the PR cites the phase
  (and the artifact) — the "no optimisation without attribution" rule.
- **The shim on/off differential** (spec 25 §9.5): the same workload
  runs back-to-back with the preload shim enabled vs disabled
  (`TEBAKO_TRACE_NO_PRELOAD=1`, where applicable — a workload that needs
  the interposition is excluded) and with `TEBAKO_RUNTIME_LAZY=0` vs
  the default lazy seeding (spec 39 §7). `benchmarks/waterfall/
  differential.sh` runs the pair and diffs the two waterfall JSONs; the
  reading is the `shim` / `interpreter-init` / `mount-open` phase deltas
  plus the counter deltas. The differential is the input to the
  post-A11 covenant row: a named phase (`mount-open`, `shim`, or
  `interpreter-init`) whose worst-leg median regresses trips the gate,
  with the bound carried in `benchmarks/covenant.yaml` once the
  first-response artifact is published (the row is PLANNED here — the
  producer (`tebako trace run --timing`) and the differential script
  SHIP in tebako#1446).
- **The gate shape after A11.** A phase regression is a covenant cell
  over the published waterfall artifact, by the same witness rules as
  §11.1.1 (the class-aware gate: a `fleet-move` passes with note; a
  named-phase `regression` fails). Until the row lands, the waterfall is
  published and read by hand.

### 11.3 The concurrency axis: the 16-way cell (added 2027-01-01, tebako#1447)

The suites measure one dispatch at a time. Agents and CI run many at
once: the shim's routing layer, the store and the block cache are shared
state, and nothing measured how they behave under sixteen simultaneous
callers.

- **The workloads.** `ruby-statloop16` and `python-statloop16`
  (`benchmarks/suite-runtime.yaml`) run the `-statloop` tree walk from 16
  threads at once, on both arms of the runtime comparison suite (the
  on-system interpreter and the tebako runtime pair) — the same walk, the
  same tree, sixteen concurrent callers. The java arm has no 16-thread
  workload yet (a named gap: it needs a Java class in
  `benchmarks/fixtures/java`).
- **The cell.** `concurrency.statloop16.median`
  (`benchmarks/covenant.yaml`): ratio-to-native, worst leg, `le`. It is
  a first-class gate row (covenant 2.0, tebako#1448): both `-statloop16`
  workloads exist on both arms, so the ordinary dashboard ratio produces
  it. Its bound is a first-calibration bound in the single-way
  `filesystem.stat.median` class; the first published run calibrates it
  and the §11.1.1 witness reports the first-fleet-calibration class
  rather than a false red.
- **The scaling factor is the axis's real question, and it is PLANNED.**
  "16-way throughput ≥ 8× single-way" is a ratio between TWO WORKLOADS on
  the same target, and no dashboard shape produces one today: a
  `ratio`/`speedup` cell divides the SAME workload across two arms, and
  `absolute`/`first-output`/`teardown-delta` divide by nothing. A
  `scaling` shape — a cell ÷ a named sibling workload's cell on the same
  triplet × target × mode, times the source's declared `parallelism` —
  is the named gap, carried as the PLANNED row
  `concurrency.scaling16.ratio` (`benchmarks/covenant.yaml`, §11.1.3);
  until it lands the factor is read from the published
  `ruby-statloop` / `ruby-statloop16` wall pair and, for the shim's own
  routing layer, from the route-level harness (libtfs-preload's
  `host_path_scaling_sixteen_way`, which prints its 1-way and 16-way
  throughput and refuses only a collapse below 1× so a small shared
  runner cannot false-trip — spec 22 §2.2).
- **What the axis reads** (tebako#1447): the shim's host-path route calls
  no longer take the engine's process-global lock (spec 22 §2.2), and
  the store's read path was already lock-free — a cache hit
  (`tebako-resolve` `PayloadCache::get`, `tebako-cli`'s runtime resolve)
  returns before the per-entry flock; only an install takes it — so
  sixteen concurrent dispatches of an installed payload contend on
  nothing in the store. A leg whose wall regresses against the
  single-way class is a contention finding, and the cell is where it
  shows.

### 11.4 The published page — the shape tebako.org consumes (added 2027-01-02, tebako#1448)

The published benchmarks page is generated in **tamatebako/tebako.org**,
not in this repo: `tools/build-perf.mjs` regenerates `src/data/perf.json`
from the bench-history branch and `benchmarks/covenant.yaml` on `main`,
and `node tools/build-perf.mjs --check` is the site's drift gate (a stale
file fails closed). The generator is woken by the bench fan-in's
`bench-update` repository_dispatch (§11) and the nightly rebuild. What
the generator expects of the covenant — the contract a covenant change
keeps:

- **Inputs.** `benchmarks/covenant.yaml` at the raw `main` URL (its
  gated `cells:` list only — the additive `planned:` list is ignored by
  today's generator, so a planned row never renders as a budget),
  `bench-history/latest/trend.json`,
  `bench-history/latest/covenant-verdict.json`, and the per-release
  verdicts + dashboards.
- **Cell grammar it validates** (identical to the schema card):
  `schema_version: 1`; non-empty `cells`; unique ids with no space; a
  finite `bound`; `comparison` in `le|ge`; optional string `unit`/`note`;
  optional `source` with non-empty string `workloads`, non-empty
  `target`, `mode` in `cold|warm`, `measure` in `wall|rss`, `shape` in
  `ratio|speedup|absolute|teardown-delta|first-output`, `aggregate:
  worst`, optional string `baseline`. A new cell of any existing shape
  passes the validator with no site change.
- **Verdict grammar it validates.** `schema_version: 1`, `verdict` in
  `pass|fail`, cells with `state` in `pass|over|absent`, and a fixed
  `class` set. The site's `CLASSES` set predates the class-aware gate
  and names `fleet-move`, `regression` and `ambiguous` only: a verdict
  carrying a `mechanical` trip fails the generator closed until the site
  adds it (a tebako.org follow-up — the covenant and the schema card
  already carry all four classes).
- **Derivation parity.** For each sourced cell the generator re-derives
  the per-triplet readings with the gate's own selection/aggregation
  rules (from the trend feed when the shape is derivable there, else the
  per-release dashboards) and requires the derived worst leg of the
  latest release to reproduce the verdict's `measured` value — a
  disagreement is a named `gate-parity` error, never a quietly divergent
  page. New gated cells must therefore be produced by `tebako-bench
  report --metrics` from the same dashboard / trend inputs.
- **Axis presentation.** `src/config/perf.ts` authors `AXIS_ORDER` /
  `AXIS_META` keyed by the cell id's first dotted segment
  (`first-response`, `boot-to-entry`, `steady`, `compile`, `filesystem`,
  `mounted-vs-native`, `memory`, `teardown`, `author-loop`). An axis
  missing there renders with its raw name and no blurb: `concurrency`
  (gated since tebako#1447) and `mmap-heavy` (once its PLANNED row
  activates) need entries, and the planned axes (`boot-bytes`,
  `update-bytes`, `store-size`) need page support for `planned:` rows
  before they render as named gaps.
- **Regeneration is the site's follow-up.** This change carries the
  covenant shape the generator already accepts (new gated ratio cells;
  planned rows outside `cells:`); the page itself regenerates on the next
  `build-perf.mjs` run against this covenant, and the axis-meta /
  `mechanical`-class / planned-row rendering edits live in
  tamatebako/tebako.org.

## 12. The controlled cross-system benchmark (added 2026-12-28, tebako#1344)

The self-fleet suites answer "is tebako regressing against its own
history?" They do not answer the competitive question: how does a
tebako package compare with Docker/OCI, Nix, uv/uvx, npm/npx, Bun,
conda, and the native host on **the same fixtures, the same runner, and
the same workload**? This section is the contract for that comparison —
evidence for reviewers and buyers, never marketing.

### 12.1 The suite document (`benchmarks/cross-system/systems.yaml`)

The single authored source of truth (schema
`schema/tebako-bench-cross-suite-v1.schema.json`, `schema_version: 1`)
declares:

- **`methodology`** — the canonical comparison fields:
  `cold_start_warm_cache`, `disk_size`, `peak_rss`, `offline_run`,
  `signature_verification`, `reproducibility`, `measurement` (prose
  definitions of exactly what each number means), plus `iterations` and
  `timeout_s`. Serialized in struct field order; `methodology.json` is
  the pretty JSON and `methodology_sha256` is the sha256 of the compact
  JSON. Both are **byte-identical across runs of the same suite
  document** — the comparability anchor.
- **`mechanisms`** — one entry per compared system with `label`,
  `pin` (the expected version substring — versions are pinned, never
  floating), optional `probe` / `version_cmd`, and the four
  **`declarations`** (`daemon_vm.required`, `jail.included`,
  `signing.included`, `reproducibility.supported`, each with a non-empty
  `note`). Declarations make unlike mechanisms explicit: what each
  mechanism does and does not include (a hidden VM, kernel isolation, a
  signature layer, a rebuild contract) is part of the published record,
  never an implicit assumption.
- **`workloads`** — the shared fixtures under
  `benchmarks/cross-system/fixtures/`: `hello-runtime`, `pydata-png`,
  `node-cli`, `metanorma-iso`, `jq-rg-toolkit`.
- **`targets`** — one row per mechanism × workload: `command` (argv,
  with `{fixture}`, `{work}`, `{out}` placeholders), optional `prepare`
  (runs BEFORE the primer and outside the measured span — image pull,
  staging), `offline_command`, `disk` (`artifact_paths` /
  `installed_paths` or an `artifact_command` / `installed_command`
  printing an integer byte count), `signature_verify`, `reproducibility`,
  optional `pin` / `probe` / `version_cmd` overriding the mechanism,
  and `notes`. `{fixture}` is `<suite-dir>/<workload.fixture>`; `{work}`
  is the row's scratch directory (cleaned per run); `{out}` is the row's
  output directory.
- **`honest_wins` / `tebako_wins`** — the explicit where-competitors-win
  and where-tebako-wins statements (`winner`, `aspect`, `detail`). Both
  are rendered verbatim on the comparison page and carried structurally
  in the report: a comparison page without honest losses is incomplete.

Semantic rules (checked by `validate --kind cross-suite` and again
before a run/report): `schema_version` and `methodology.version` are 1;
`iterations >= 1`; every methodology prose field and declaration note is
non-empty; every target names a declared mechanism and workload; row
selectors (`<mechanism>:<workload>`) are unique; every row has a
non-empty `command`, an effective `version_cmd` (target or mechanism),
and an effective `pin` (target or mechanism).

### 12.2 Row execution (`tebako-bench cross run`)

```text
tebako-bench cross run --suite <systems.yaml> --out <dir>
                       [--row <mechanism>:<workload>]...
                       [--iterations <n>] [--created-at <RFC3339Z>]
                       [--runner <label>]
```

Rows run one at a time through the same in-process sampler (§4) — no
shell `time`, no `curl`, no host wrappers; competitor binaries are
spawned as the subject under test. Per row, in order:

1. **Availability probe** (target `probe`, else mechanism `probe`): a
   spawn failure, timeout, or non-zero exit yields an explicit
   `unavailable` row with a loud `reason` — a missing competitor is a
   skipped gap, never a pass.
2. **Version probe + pin match**: `version_cmd` output is recorded in
   `versions.observed`; if it does not contain the effective `pin`, the
   row is `failed` (never a silent substitute).
3. **Prepare** (after probe/version, outside the measured span).
4. **Primer + measured iterations**: one unmeasured primer invocation
   warms the caches, then `iterations` fresh invocations of `command`.
   `cold_start_warm_cache_s` is the median wall time; `peak_rss_bytes`
   is the maximum sampled peak RSS across the measured invocations. A
   spawn failure, timeout, or non-zero exit fails the row loudly.
5. **Disk size**: artifact and installed bytes from the declared paths
   (regular files; symlinked files are not followed and count 0;
   directories recurse deterministically) or from the declared integer
   command output. `null` with a note in `notes` when no measurable
   path/command exists — the container daemon/VM disk and shared
   content stores are excluded and named in declarations.
6. **Offline run**: `offline_command` (else `command`) once with
   `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY` (and lowercase) set to the
   closed loopback port `http://127.0.0.1:9`, `NO_PROXY` empty and
   `TEBAKO_OFFLINE=1`. Exit 0 is `pass`; anything else is `fail` with
   the exit and log tail. This proves the warm-cache run needs no
   outbound HTTP; it is not a firewall.
7. **Signature/trust verification**: the target's declared
   `signature_verify.command` through the sampler → `measured` with
   seconds, `failed` on non-zero/timeout, `untested` when the mechanism
   declares signing but no command is authored for the target,
   `unsupported` when the mechanism declares no signing layer.
8. **Reproducibility**: the declared `reproducibility.command` runs
   twice with distinct `{artifact}` paths; equal non-empty files are
   `reproduced` (digest recorded), differing files `not-reproduced`,
   non-zero/missing/empty `failed`; no command is `untested` when the
   mechanism declares reproducibility support and `unsupported`
   otherwise.

Every invocation's stdout+stderr lands under `<out>/logs/<row-id>/`
(probe, version, prepare, prime, iter-N, disk, offline, signature,
repro). `cross run` writes:

- `<out>/rows.json` — `schema_version: 1` (`schema/tebako-bench-cross-row-v1.schema.json`):
  `suite`, the canonical `methodology` + `methodology_sha256`, `generated_at`,
  `runner` (`runs_on`, `os`, `arch`, `cpus`, `ram_bytes`, and CI image
  identity `image_os`/`image_version` when present), and `rows[]` — each
  carrying `id` (`<mechanism>-<workload>`), mechanism/workload, `status`
  (`ok` | `failed` | `unavailable`), `reason` (required for failed /
  unavailable, forbidden for ok), `versions` (`mechanism_label`, `pin`,
  `observed`), `methodology_sha256`, the mechanism's `declarations`, the
  exact `rerun` command, `measurements` (ok rows only: cold start,
  iterations, artifact/installed disk bytes, peak RSS, offline outcome,
  signature verification outcome, reproducibility outcome), and `notes`.
- `<out>/methodology.json` — the canonical pretty methodology.
- `<rows>.sha256` — the per-asset sidecar in the coreutils grammar
  (`<64 lowercase hex>  <name>`).

Exit codes follow §8: `0` at least one row is `ok`; `1` every selected
row failed/unavailable (the rows document is still written); `2`
operational error (unreadable/invalid suite, unknown `--row` selector).

### 12.3 The report (`tebako-bench cross report`)

```text
tebako-bench cross report --suite <systems.yaml> --rows <rows.json>
                          --md <page.md> --json <report.json>
                          [--id <id>] [--created-at <RFC3339Z>]
                          [--runner <s>] [--toolchain <s>] [--os <s>]
                          [--triplet <t>] [--tebako-version <v>]
                          [--source-commit <40|64 hex>] [--tag <tag>]
                          [--signature none|classical|pqc|both]
                          [--artifact-url <base-url>]
```

The report, page and rows MUST share one directory (an error otherwise)
so the spec 47 §3 offline verifier finds every evidence file beside the
verdict.

- **`report.json`** is a spec 47 verdict document (`schema_version: 1`,
  `kind: "benchmark"`, `id`, `created_at`, `subject`, `inputs`,
  `result`, `evidence`, `signature`) plus the additive `cross_system`
  block (schema `schema/tebako-bench-cross-report-v1.schema.json`):
  `suite`, `methodology` + `methodology_sha256`, the mechanism version
  matrix (`id`, `label`, `pin`, `declarations`, observed versions),
  every row, `honest_wins`, `tebako_wins`, `artifacts` (`rows.json` and
  the page with their sha256 and optional URLs), and `citation` (the
  cite-the-immutable-URL-plus-digest rule and the report's sidecar
  name). `result.status` is `fail` on any failed row, `inconclusive`
  when any row is unavailable (a loud gap is never a pass), `pass`
  otherwise; `result.checks[]` has one row per benchmark row (`pass` /
  `skip` / `fail` with its summary detail). `subject` carries the tag
  (with `source_commit`) and the rows and page artifacts.
  `evidence[]` names `rows.json` and the page with their sha256 — the
  page's digest is the sha256 of the rendered page bytes.
- **`page.md`** — the rendered comparison page: methodology (prose +
  digest), run inputs, version matrix (per mechanism and per row),
  mechanism declarations (daemon/VM, jail, signing, reproducibility
  notes), the measurements table (cold start, artifact/installed disk,
  peak RSS, offline run, signature verify, reproducibility), loud
  skipped/unavailable and failed sections, **where competitors win
  (honest losses)** and **where tebako wins** rendered verbatim,
  the one-command local reproduction (`benchmarks/cross-system/run.sh
  --row native:hello-runtime --out …`), the per-row exact rerun
  commands, and the artifact digests. An unavailable row is never
  rendered as a pass.
- **Sidecars**: `report.json`, `page.md` and `rows.json` each get a
  per-asset `<name>.sha256` sidecar; no aggregate `SHA256SUMS` (spec 47
  §5, tebako#1323).
- **Signing**: `tebako-bench` stays pure Rust and never signs. The
  `--signature` claim (`none` default, `classical`, `pqc`, `both`)
  records in `signature` which detached arm(s) the publication step
  produces; the workflow signs `report.json` with
  `tebako sign --no-sums <report.json>` and the spec 47 verifier
  (`tebako audit evidence verify`) applies unchanged.
- The harness validates the produced report against BOTH gates
  (embedded schema + model semantics) before writing; a harness-produced
  invalid report is an operational error.

`validate --kind cross-rows` and `validate --kind cross-report` run the
same two gates on an existing document.

### 12.4 One-command local reproduction

```console
$ benchmarks/cross-system/run.sh --row native:hello-runtime \
    --out out/cross-native-hello-runtime
```

`run.sh` resolves the repo root from its own location, uses
`$TEBAKO_BENCH_BIN` when set (else `$CARGO_TARGET_DIR/debug/tebako-bench`
or `target/debug/tebako-bench`, building `tebako-bench` when absent),
runs `cross run` for the selected row(s) (all targets when `--row` is
absent), then `cross report` into the same `--out` directory. The run
writes `rows.json`, `methodology.json`, `report.md`, `report.json` and
their sidecars, and records the exact command per row in `rows[].rerun`.
Re-running the same row against an unchanged `systems.yaml` produces
byte-identical `methodology.json` and `methodology_sha256` fields.

### 12.5 Publication and CI

`.github/workflows/cross-benchmark.yml` runs the matrix on a schedule
(weekly) and on `workflow_dispatch`; it does not run per-PR (§0). The
workflow:

- builds `tebako-bench` and runs the selected mechanisms' rows on a
  Linux runner with the competitor toolchains provisioned on a
  best-effort basis (Docker, Nix, uv, npm, Bun, conda, plus the host
  interpreters and a stably installed `tebako`); a mechanism that is
  absent is an explicit `unavailable` row, never a failed workflow and
  never a pass;
- renders `cross-report.json` + `cross-report.md` with
  `--signature classical` and the immutable artifact base URL, signs the
  report with `tebako sign --no-sums`, verifies it with
  `tebako audit evidence verify`, and validates the report with
  `tebako-bench validate --kind cross-report`;
- publishes the per-run entry (`<tag>/` or `run-<run-id>/`) plus the
  `latest/` mirror on the `bench-history` branch under
  `cross-system/` (report, page, rows, methodology, sidecars, and the
  detached signature), and wakes tebako.org with the existing
  `bench-update` repository dispatch (soft-fail; the site's nightly
  rebuild is the fallback). The site's comparison page links the
  current report and the methodology from those stable `latest/` URLs;
  the report's `citation` block carries the immutable URL + digest rule.

### 12.6 Scope and limits

This is evidence, not a benchmark race. The report must state, in the
rendered page and structurally in the report, where competitors win
(kernel isolation, ecosystem breadth, declarative store, toolchain
integration) as loudly as where tebako wins. Container rows measure the
host-visible CLI process tree only (container memory and VM disk are
excluded and declared); the offline probe is a proxy-env check, not a
firewall; version pins are recorded beside every number. `tebako-bench`
and its fixtures remain CI tooling, never shipped (§0).

## 13. The competitive benchmark lane (added 2026-12-30, tebako#1389)

The cross-system suite (§12) compares tebako with general delivery
mechanisms (Docker, Nix, uv, npm, Bun, conda, native). The competitive
lane answers the adoption question directly: how does a tebako package
compare with the tools users evaluate against, **on the same fixture app
per language family, the same host, through the same in-process
sampler** — PyInstaller and Nuitka for Python; `bun build --compile`,
`deno compile`, pkg and nexe for Node/Bun; AppImage and a plain
Docker/OCI image generically. It is evidence for reviewers and buyers,
never marketing.

### 13.1 The suite document (`benchmarks/competitive/competitive.yaml`)

Authored YAML (`schema/tebako-bench-competitive-suite-v1.schema.json`,
`schema_version: 1`, `benchmark_verdict_schema: 1`):

- **`methodology`** — the canonical fields: `build_time`,
  `artifact_size`, `latency`, `peak_rss`, `cpu_time`,
  `isolation_posture`, `offline_run`, `measurement`, plus `iterations`,
  `timeout_s` and `build_timeout_s`. Serialized in struct field order;
  `methodology.json` is the pretty JSON and `methodology_sha256` is the
  sha256 of the compact JSON — byte-identical across runs of the same
  suite document.
- **`families`** — one shared fixture app per language family:
  `description`, `fixture` (directory relative to the suite file) and
  `entry` (the fixture file inside it). `python` (deterministic PNG),
  `node` (deterministic JSON), `generic` (POSIX shell hello).
- **`mechanisms`** — one entry per competitor: `label`, `probe`
  (presence check), `version_cmd`, `pin` (the expected version substring
  — versions are pinned, never floating), and the structured
  **`posture`**: `filesystem_policy` (`none` | `userland-vfs-jail` |
  `kernel-namespaces` | `default-deny-permissions`), `resource_caps`
  (`none` | `rlimit` | `cgroup`) and `signature_provenance` (`none` |
  `opt-in-detached-signature` | `registry-image-digest`), each with a
  non-empty note. The declarations make unlike tools comparable: what
  each mechanism does and does not include is part of the published
  record.
- **`targets`** — one row per mechanism × family: `artifact` (the name
  the build produces under `{artifact_dir}`), `build` and `run` argv,
  optional `offline_run`, `size` (`packed_paths` / `packed_command`,
  `uncompressed_paths` / `uncompressed_command`, `note`), optional
  `pin` / `probe` / `version_cmd` overrides and `notes`. Placeholders:
  `{suite}`, `{fixture}`, `{entry}`, `{project}` (a fresh copy of the
  fixture app staged per row so no build mutates the fixture), `{work}`,
  `{out}`, `{artifact_dir}`, `{artifact}`.
- **`honest_wins` / `tebako_wins`** — the explicit where-competitors-win
  and where-tebako-wins statements (`winner`, `aspect`, `detail`),
  rendered verbatim on the page and carried structurally in the verdict.

Semantic rules (checked by `validate --kind competitive-suite` and again
before a run/report): `schema_version` and
`benchmark_verdict_schema` are 1; `methodology.version` is 1;
`iterations`, `timeout_s`, `build_timeout_s` >= 1; every methodology
prose field, family field and posture note is non-empty; every target
names a declared mechanism and family; selectors
(`<mechanism>:<family>`) are unique; every row has a non-empty
`artifact`, `build` and `run`, an effective `version_cmd` and an
effective `pin`; a `size` block declares `packed_paths` or
`packed_command`, and its uncompressed paths and command are mutually
exclusive.

### 13.2 The competitor adapter layer and row execution

`tebako-bench competitive run --suite <competitive.yaml> --out <dir>
[--row <mechanism>:<family>]... [--iterations <n>] [--created-at
<RFC3339Z>] [--runner <label>] [--tebako-bin <path>]`

(`TEBAKO_BENCH_TEBAKO_BIN` is the env twin of `--tebako-bin`: it
replaces the `tebako` program of tebako rows for a local dry run against
a locally built binary.) Rows run one at a time through the §4 sampler.
Per row, in order:

1. **Presence probe** (`probe` on the target, else on the mechanism):
   a spawn failure is `status: unavailable`, `present: false`,
   `reason_code: competitor-absent`, with a reason naming the competitor
   (`competitor-absent: <name> — probe '<argv>' could not be spawned:
   …`); a non-zero exit or timeout is `competitor-unavailable`. A
   missing competitor is a loud row, never a dropped row and never a
   pass.
2. **Version probe + pin match**: output is recorded in
   `versions.observed`; a mismatch is `status: failed`, `present: true`,
   `reason_code: version-mismatch` (never a silent substitute).
3. **Fixture staging**: the family fixture directory is copied to
   `{project}`; a missing fixture or entry is `fixture-missing`.
4. **Build** (bounded by `build_timeout_s`): measured wall time is
   `build_time_s`; a spawn failure / non-zero exit is `build-failed`, a
   timeout `build-timeout`.
5. **Cold run**: the first invocation immediately after the build (no
   primer): `cold_start_ms`. Failure is `cold-run-failed`; timeout
   `run-timeout`.
6. **Warm runs**: `iterations` further invocations of `run`:
   `warm_start_ms` is the median wall time, `peak_rss_bytes` the maximum
   sampled peak RSS, `cpu_user_s` / `cpu_sys_s` the medians and
   `cpu_time_s` their sum. Failure is `warm-run-failed`.
7. **Offline run**: `offline_run` (else `run`) once with the closed
   proxy env and `TEBAKO_OFFLINE=1`; exit 0 is `pass`. Recorded in
   `posture.offline_run`.
8. **Size**: `packed_bytes` and `uncompressed_bytes` from the declared
   paths (regular files summed, directories recursed) or a declared
   command printing an integer byte count. A fact that cannot be
   measured is `null` with a named note — never zero, never estimated.

Each invocation's stdout+stderr lands under `<out>/logs/<row-id>/`.
`competitive run` writes `<out>/rows.json` (schema
`schema/tebako-bench-competitive-rows-v1.schema.json`) and
`<out>/methodology.json` with their `.sha256` sidecars. An absent
competitor's row carries `present: false` with its absence reason; a
present tool's broken number carries `present: true` with a failure
reason.

### 13.3 The verdict (`tebako-bench competitive report`)

```text
tebako-bench competitive report --suite <competitive.yaml> --rows <rows.json>
                                --md <page.md> --json <verdict.json>
                                [--id <id>] [--created-at <RFC3339Z>]
                                [--runner <s>] [--toolchain <s>] [--os <s>]
                                [--triplet <t>] [--tebako-version <v>]
                                [--source-commit <40|64 hex>] [--tag <tag>]
                                [--signature none|classical|pqc|both]
                                [--artifact-url <base-url>]
```

The verdict document is a spec 47 verdict (`schema_version: 1`,
`kind: "benchmark"`, `id`, `created_at`, `subject`, `inputs`, `result`,
`evidence`, `signature`) plus the top-level
`benchmark_verdict_schema: 1` and the additive `competitive` block
(schema `schema/tebako-bench-competitive-verdict-v1.schema.json`):

- `methodology` + `methodology_sha256`, `families`, `competitors` (one
  row per mechanism with `present`, `reason_code`/`reason` when absent,
  `families`, `observed` versions and its declared `posture`), `rows`,
  `honest_wins`, `tebako_wins`, `artifacts` (rows.json,
  methodology.json, page with sha256 and optional URLs) and `citation`
  (the cite-the-immutable-URL-plus-digest rule and the report sidecar
  name).
- `result.status` is `fail` on any failed row, `inconclusive` when any
  row is unavailable (a loud gap is never a pass), `pass` otherwise;
  `result.checks[]` has one row per benchmark row (`pass` / `skip` /
  `fail`).
- `evidence[]` names `rows.json`, `methodology.json` and the page with
  their sha256. The report, page, rows and methodology share one
  directory so the spec 47 §3 offline verifier finds every evidence file
  beside the verdict; each gets a per-asset `.sha256` sidecar.
- `--signature` records the detached arm(s) the publication step
  produces (`none` default, `classical`, `pqc`, `both`). `tebako-bench`
  never signs.

The page renders the methodology, the language families, the competitor
presence + isolation-posture matrix, the measurements table, the absent
and failed sections, the honest wins / tebako wins verbatim, the
one-command reproduction (`benchmarks/competitive/run.sh --out …`), the
per-row exact rerun commands and the artifact digests. An unavailable
row is never rendered as a pass.

### 13.4 Publication and signing

`.github/workflows/competitive-benchmark.yml` runs weekly (Tuesday
04:41 UTC), on `workflow_dispatch` and on a release publish — never on
pull requests and never required. It builds `tebako-bench`, provisions
the pinned competitors best-effort (a missing tool becomes a
`present: false` row), runs the lane on an `ubuntu-24.04` runner, renders
the verdict with `--signature both` when the signing plane is armed
(`classical` without a PQC key, `none` with signing disarmed), validates
it with `validate --kind competitive-verdict`, and stages the single
verdict + sidecar + evidence for the existing durable-verdict lane
(`.github/workflows/lib/verdict-publish.sh`): the same signer
(`tebako-pkg sign --key-file … --pqc-key-file … --no-sums`), the same
write-once release-asset upload on a release event and the same workflow
artifact otherwise. The run is mirrored to `bench-history` under
`competitive/<tag-or-run>/` and `competitive/latest/` (the latest mirror
also carries the stable `competitive-verdict.json` + sidecar the site
cites), and wakes tebako.org with the existing `bench-update` dispatch.

### 13.5 Scope and limits

Publishable numbers come only from a quiet, dedicated runner: the
canonical methodology says so, and the verdict records the runner
identity beside every number. A local run on a loaded host is a
correctness dry run and must be labelled as such. Container rows measure
the host-visible CLI process tree only; the offline probe is a
proxy-env check, not a firewall; the competitor pins are recorded beside
every number and a drifted runner produces loud red rows. The
methodology and exact reproduction commands are documented in
`docs/competitive-benchmark.md`. `tebako-bench` and its fixtures remain
CI tooling, never shipped (§0).

## 14. The decompressed-block cache: the steady.io measurement note (added 2027-01-01, tebako#1442)

Spec 20 §9 introduces a machine-wide cache of decompressed limnifs
blocks. This section records — as a **note, not a gate** — how the
`steady.io` axis measures it and what the numbers must show before the
covenant cell moves.

### 14.1 The cell and why it reads what it reads

`steady.io.throughput` (`benchmarks/covenant.yaml`, `ge`,
ratio-to-native, bound `0.7` — raised by covenant 2.0, tebako#1448; `0.20`
before — measured worst `0.30` on a shared CI runner) is the `-ioread`
workload of the runtime comparison suite
(`benchmarks/suite-runtime.yaml`): 128 sequential passes over a 64 MiB
fixture, in-image for the tebako arm and host bytes for the on-system
arm, warm. The published theory of the cell is that "the in-image
sequential read pays the decompression path per pass". With a block
cache in front of the slab engine (spec 20 §9):

- pass 1 of a process decodes each 256 KiB block once (`decompressed`
  ≈ the fixture's block count, `misses` = that count);
- passes 2..128 are slices of resident blocks (`hits` × the read count,
  `decompressed` flat) — 8 GiB of per-leg reads over 64 MiB of decoded
  plaintext instead of 128 × 64 MiB of decompression;
- a second process on the same machine (the shared region) starts at
  pass 2: `hits_shared` grows, `decompressed` stays at zero.

### 14.2 The counter signature to look for

Run the runtime suite with the trace bus armed (`TEBAKO_TRACE=<file>`
in the cell's environment — spec 25 §2). Each leg emits:

- one `blockcache` `config` event per image mounted
  (`slot_bytes`, `slots`, `blocks`, `shared`, `disk`), and
- one `blockcache` `summary` event per process teardown (the unmount of
  a backend that used the process-global cache) with `hits`,
  `hits_memory`, `hits_shared`, `hits_disk`, `misses`, `decompressed`,
  `decompressed_bytes`, `decompress_us`, `served_bytes`, `rejected`,
  `evictions`.

The measurement is the **hit share** `hits / (hits + misses)` and the
**decompressed share** `decompressed_bytes / served_bytes` across the
leg: the workload is steady-state by construction (§10), so the hit
share must approach 1 and the decompressed share approach
`fixture bytes / 128 / fixture bytes` = 1/128. A leg whose `rejected`
is non-zero is an integrity finding, not a performance one — record it
beside the numbers. A leg whose `evictions` is of the order of the
fixture's blocks means the budget (default 64 MiB) is smaller than the
workload's working set: the cache fell into the sequential-scan
pattern and served nothing, and `TEBAKO_BLOCK_CACHE_MAX` (per image)
should be raised for that suite.

### 14.3 The two control arms

The comparison is only meaningful against the cache's own off switch —
both are environment variables, no code change, one runner, adjacent
cells (§2's interleave rule):

| arm | environment | what it proves |
|-----|-------------|----------------|
| cache off | `TEBAKO_BLOCK_CACHE_MAX=0` | the pre-change baseline (today's ratio class) |
| cache on, private | `TEBAKO_BLOCK_CACHE_SHARED=0` | the in-process gain alone |
| cache on, shared | default | the machine-wide gain (cross-process reuse) |

The on-system arm is unchanged by either. Locally, a dry run of `tfs
extract` over an image with `TEBAKO_BLOCK_CACHE_MAX=0` against the same
image with the cache on is the quickest correctness-and-direction
check; it is a dry run and must be labelled as such (§13.5's rule).

### 14.4 The memory axis

`memory.rss.peak` (bound 640 MiB absolute, worst measured 470 MB) is the
constraint the cache must stay inside (the A11 memory budget). The
cache's own contribution is bounded by construction:

- `TEBAKO_BLOCK_CACHE_MAX` (default 64 MiB) bounds the plaintext a
  process holds per image; one mapping serves both the shared and the
  private case (spec 20 §9.2), so the ceiling is not doubled;
- the mapping is demand-paged: only filled slots are resident, and a
  private eviction calls `madvise(MADV_DONTNEED)` to return the pages;
- the descriptor table is 64 B per slot (a 64 MiB budget over 8 KiB
  blocks is 8192 slots ≈ 512 KiB).

A shared region touches each block's pages once per machine rather than
once per process, which is a resident-set reduction on a multi-process
leg (the spawn-heavy cells of §10.6), not an increase.

### 14.5 What this change does NOT do

- Covenant 2.0 (tebako#1448) raises the `steady.io.throughput` bound to
  `0.7` — the parity-class bound under the issue's ≥ 0.8× quiet-runner
  expectation named below — as the published bound; the block cache
  remains the producer the bound expects. A re-baseline to a measured fleet reading still carries the
  run id and the counters' hit share in the cell's note (§11.1.3).
- It publishes no numbers. No bench run was executed in this change:
  the unit and contract tiers prove the mechanics (spec 20 §9.7), the
  measurement is the bench runner's leg.
- It does not change the suite documents: `-ioread` already produces
  the signature §14.2 reads.
