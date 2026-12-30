# Competitive benchmark — tebako head to head

The competitive lane (spec 27 §13, tebako#1389) answers the question users
ask first: how does a tebako package compare with the tool they already
know? It runs **the same fixture app per language family, on the same
host, through the same in-process sampler** for tebako and for every
competitor that exists for that family:

| family | tebako | competitors |
|---|---|---|
| python | `tebako press --engine python` | PyInstaller, Nuitka |
| node | `tebako press --engine node` | `bun build --compile`, `deno compile`, pkg, nexe |
| generic | — | AppImage (`appimagetool`), Docker/OCI image |

Every competitor is optional. A competitor that is not installed is an
explicit row with `present: false` and a named reason
(`competitor-absent: <name> — probe '…' could not be spawned: …`); a tool
that is present but whose build or run fails is a loud `present: true`
failed row. No row is ever silently dropped and no number is ever
fabricated.

## What is measured

| metric | definition |
|---|---|
| build time (`build_time_s`) | wall seconds of the target's declared build command, once, through the sampler: the full cost of turning the fixture into the distributable artifact |
| packed size (`packed_bytes`) | bytes of the distributable the user ships (declared paths, or a declared command printing integer bytes, e.g. `docker save \| wc -c`) |
| uncompressed size (`uncompressed_bytes`) | bytes of the artifact's uncompressed on-disk form where one exists (an uncompressed single executable counts as its own uncompressed form; a staged AppDir; docker's uncompressed layer total); `null` **with a named note** when the tool does not expose one — never zero, never estimated |
| cold latency (`cold_start_ms`) | wall time of the first invocation of the built artifact immediately after the build (no primer, cold OS caches) |
| warm latency (`warm_start_ms`) | median wall time of `iterations` further invocations (warm cache) |
| peak RSS (`peak_rss_bytes`) | maximum sampled peak RSS across the measured warm invocations (macOS `wait4` bytes; Linux child `VmHWM`; Windows `PeakWorkingSetSize`). Container rows measure the host-visible CLI process tree only — container memory is excluded and declared |
| CPU time (`cpu_time_s`, `cpu_user_s`, `cpu_sys_s`) | median child user + sys CPU across the measured warm invocations |
| isolation posture | structured facts per mechanism: `filesystem_policy` (`none` / `userland-vfs-jail` / `kernel-namespaces` / `default-deny-permissions`), `resource_caps` (`none` / `rlimit` / `cgroup`), `signature_provenance` (`none` / `opt-in-detached-signature` / `registry-image-digest`) — each with a note — plus the measured `offline_run` outcome |
| offline run | the run command once with `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY` (and lowercase) pointed at `127.0.0.1:9`, `NO_PROXY` empty, `TEBAKO_OFFLINE=1` (docker rows use `docker run --network none`); exit 0 is `pass`. A proxy-env probe, not a firewall |

The canonical methodology prose lives in
`benchmarks/competitive/competitive.yaml`; its compact JSON is hashed to
`methodology_sha256`, which is byte-identical across runs of the same
suite document. The number is comparable only against the same
methodology digest.

## Where competitors win (honesty law)

The suite carries the authored concessions and the comparison page
renders them verbatim:

- **Docker/OCI — kernel isolation**: namespaces, cgroups and seccomp
  contain a hostile native extension behind a kernel boundary; tebako's
  jail is a declarative userland VFS policy with rlimits.
- **Docker/OCI — ecosystem and tooling**: registries, multi-arch builds,
  orchestration; tebako ships curated artifacts.
- **PyInstaller — Python packaging breadth**: hooks for the PyPI
  native-extension graph; the fixture here is pure stdlib.
- **Nuitka — compiled Python execution speed**: Nuitka compiles Python to
  C; tebako runs the interpreter from the mounted env image.
- **Bun — JS toolchain integration**: transpiler, package manager, test
  runner, single-binary compiler in one tool.
- **Deno — secure-by-default permissions**: `deno compile` bakes a
  default-deny allow-list into the executable; tebako's jail is opt-in.
- **AppImage — Linux desktop distribution**: .desktop/icon/mime
  integration; tebako packages have no desktop integration.

Where tebako wins: single-file no-daemon delivery, one mechanism across
language families, jail + resource caps in one policy, and offline
verification of classical + post-quantum signatures.

## Reproduce locally

```console
$ benchmarks/competitive/run.sh --out out/competitive
```

optional selectors/flags:

```console
$ benchmarks/competitive/run.sh --row tebako:python --row bun-compile:node \
    --out out/competitive --iterations 3 --runner "my host"
```

`run.sh` builds `tebako-bench` when no binary is found (`TEBAKO_BENCH_BIN`
or `$CARGO_TARGET_DIR/debug/tebako-bench` override), runs the selected
rows (all targets when `--row` is absent), then renders
`competitive-verdict.json` + `competitive-page.md` + `methodology.json`
beside `rows.json` and their `.sha256` sidecars. Per-row exact rerun
commands are recorded in `rows[].rerun` and printed on the page.

A local run on a busy host measures the host, not the tools: label it
with `--runner "local <host>"` and treat it as a correctness dry run.
Publishable numbers come from the scheduled workflow on a quiet runner.

### Dry run against a locally built tebako binary

```console
$ export CARGO_TARGET_DIR="$PWD/target"
$ cargo build -p tebako-bench -p tebako-cli
$ cargo build -p tebako-bootstrap
$ TEBAKO_BOOTSTRAP="$CARGO_TARGET_DIR/debug/tebako-bootstrap" \
  benchmarks/competitive/run.sh --tebako-bin "$CARGO_TARGET_DIR/debug/tebako" \
    --runner "local dry run" --out out/competitive-dryrun
```

(Tebako rows use the given binary for every `tebako` argv; everything
else probes the host. `TEBAKO_BENCH_TEBAKO_BIN` is the env twin of
`--tebako-bin`. `TEBAKO_BOOTSTRAP` points a locally built `tebako press`
at the locally built bootstrap: a checkout whose version has not been
released yet cannot fetch its own bootstrap asset from the release page.)

### Where the publishable numbers come from

`.github/workflows/competitive-benchmark.yml` runs weekly (Tuesday
04:41 UTC), on `workflow_dispatch`, and on a release publish — never on
pull requests and never as a required check. On an `ubuntu-24.04` runner
it provisions the pinned competitors (PyInstaller 6.11.1, Nuitka 2.5.4,
bun 1.2.20, deno 2.1.7, `@yao-pkg/pkg` 5.16.1, nexe 4.0.0, appimagetool
continuous, the runner's docker, the pinned tebako CLI release binary),
runs the lane, validates the verdict
(`tebako-bench validate --kind competitive-verdict`), and hands the
verdict to the existing durable-verdict lane
(`.github/workflows/lib/verdict-publish.sh`), which signs it with the
classical and PQC arms when the signing plane is armed and uploads the
verdict, its sidecar, its arms and its evidence (write-once release
assets on a release event, a workflow artifact otherwise). The run is
also mirrored to the `bench-history` branch under `competitive/<tag-or-run>/`
and `competitive/latest/`.

## The verdict document

`competitive-verdict.json` is a spec 47 verdict (`schema_version: 1`,
`kind: "benchmark"`) with `benchmark_verdict_schema: 1` at the top level
and an additive `competitive` block:

```json
{
  "benchmark_verdict_schema": 1,
  "schema_version": 1,
  "kind": "benchmark",
  "id": "competitive-bench-20261230T041500Z-<methodology8>",
  "created_at": "…Z",
  "subject": [{"kind": "tag", "ref": "v2.8.112", "commit": "…"}, "artifact rows"] ,
  "inputs": {"runner": "github-actions ubuntu-24.04", "toolchain": "...", "os": "linux",
             "triplet": "linux-gnu-x86_64", "tebako_version": "…", "source_commit": "…"},
  "result": {"status": "pass|fail|inconclusive", "checks": ["one per row"]},
  "evidence": [{"name": "rows.json", "sha256": "…"},
               {"name": "methodology.json", "sha256": "…"},
               {"name": "competitive-page.md", "sha256": "…"}],
  "signature": {"signed": true, "classical": {"asc": "…verdict.json.asc"},
                "pqc": {"asc": "…verdict.json.pqc.asc"}},
  "competitive": {
    "schema_version": 1,
    "suite": "competitive-v1",
    "methodology": {"version": 1, "…": "canonical prose", "iterations": 3,
                    "timeout_s": 300, "build_timeout_s": 1800},
    "methodology_sha256": "…",
    "families": [{"id": "python", "description": "…", "fixture": "fixtures/python", "entry": "pydata_png.py"}],
    "competitors": [{"id": "pyinstaller", "label": "PyInstaller", "pin": "6.",
                     "present": false, "reason_code": "competitor-absent",
                     "reason": "competitor-absent: pyinstaller — probe 'pyinstaller --version' could not be spawned: …",
                     "families": ["python"], "observed": [],
                     "posture": {"filesystem_policy": {"policy": "none", "note": "…"}, "…": "…"}}],
    "rows": [ {"id": "tebako-python", "mechanism": "tebako", "family": "python",
               "status": "ok", "present": true, "versions": {"…": "…"},
               "posture": {"…": "…", "offline_run": {"status": "pass", "detail": "…"}},
               "rerun": "benchmarks/competitive/run.sh --row tebako:python --out out/competitive-tebako-python",
               "measurements": {"build_time_s": 0.0, "cold_start_ms": 0.0, "warm_start_ms": 0.0,
                                "warm_iterations": 3, "peak_rss_bytes": 0, "cpu_time_s": 0.0,
                                "cpu_user_s": 0.0, "cpu_sys_s": 0.0,
                                "size": {"packed_bytes": 0, "uncompressed_bytes": null,
                                         "notes": ["named reason when null"]}}} ],
    "honest_wins": [{"winner": "docker", "aspect": "kernel isolation", "detail": "…"}],
    "tebako_wins": [{"winner": "tebako", "aspect": "single-file no-daemon delivery", "detail": "…"}],
    "artifacts": [{"name": "rows.json", "sha256": "…", "url": "…"},
                  {"name": "methodology.json", "sha256": "…"},
                  {"name": "competitive-page.md", "sha256": "…"}],
    "citation": {"rule": "Cite the immutable artifact URL plus its sha256 digest …",
                 "artifact_url": "…", "report_url": "…", "report_sidecar": "…sha256"}
  }
}
```

Rules enforced by both gates (`tebako-bench validate --kind competitive-verdict`):

- `benchmark_verdict_schema` is `1`; `schema_version` is `1`; `kind` is
  `benchmark`; spec 47 shape rules apply unchanged (verdict id grammar,
  RFC 3339 UTC, subject rows, inputs, checks, evidence bare names,
  signature arms).
- A row with `status: ok` has `present: true`, no reason, measurements,
  and an `offline_run` outcome.
- A row with `status: unavailable` has `present: false`, an absence
  `reason_code` (`competitor-absent` or `competitor-unavailable`), and a
  non-empty reason naming the competitor.
- A row with `status: failed` has `present: true`, a failure
  `reason_code` (`version-mismatch`, `fixture-missing`, `build-failed`,
  `build-timeout`, `cold-run-failed`, `warm-run-failed`, `run-timeout`),
  and a non-empty reason.
- A competitor with `present: false` carries an absence reason code and
  a named reason.
- A null `packed_bytes` or `uncompressed_bytes` carries a named note.
- `result.status` is `fail` when any row failed, `inconclusive` when any
  row is unavailable (a loud gap is never a pass), `pass` otherwise.

## Offline verification

```console
$ tebako audit evidence verify competitive-verdict.json
```

The spec 47 verifier checks the shape, the evidence digests, the subject
digests and the classical + PQC signature arms against the trusted
keyring, with no network. Unsigned stays first-class
(`TEBAKO_REQUIRE_SIGNED=1` fails closed).

## Scope and limits

This is evidence, not a benchmark race. Concurrent CI load and runner
image drift move wall-clock numbers; only quiet-runner verdicts with
their runner identity recorded beside the numbers are publishable.
Container rows measure the host-visible CLI process tree only. The
offline probe is a proxy-env check, not a firewall. The competitor
toolchain pins live in `benchmarks/competitive/competitive.yaml` and the
workflow; a drifted runner produces loud red rows, never silent
substitutes. `tebako-bench` and its fixtures remain CI tooling, never
shipped.
