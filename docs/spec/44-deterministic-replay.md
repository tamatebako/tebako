# 44 — Deterministic replay: a recorded run, replayed from its journal

**Status: SHIPPED** (the record journal vocabulary, the replay engine,
the `tebako run --record` extension and the `tebako replay` verb are in
tebako-cli; §7 names what stays achievable-only-by-declaration and is
not papered over). Owner: `crates/tebako-cli/src/replay.rs`; the
journal grammar is spec 40's, the report schema is
`docs/spec/schemas/replay-report.yaml`.

## 1. The property

A tebako run is a function of its inputs: the package bytes, argv, the
working directory, the pinned environment, the declared read-set, the
seed pins, and the time-source class. The audit ledger (spec 40) already
records the decisions the loader and driver make; this spec adds the
recorded-run vocabulary and a replay engine that re-executes a recorded
run under exactly those pins and proves the outputs byte-for-byte.

The law is **evidence over assertion**. A replay does not say "looks
similar": it compares the SHA-256 and byte count of every output stream
and the exit code against the values recorded at run time. Anything the
engine cannot make deterministic — wall clock, host entropy, network —
is **named** as a source class and either pinned by declaration
(`--clock-free`, `--pin-time`, `--seed`, `--hermetic`) or refused with a
named finding. Silent drift is a failure mode of the engine, never a
verdict.

```
tebako run --record <run-id> [pins] <pkg> [--] [<args>…]   → journal
tebako replay <run-id> [--journal <path>] [--package <path>] [--json]
```

## 2. Recording (`tebako run --record <run-id>`)

### 2.1 What is pinned

`tebako run` keeps its dispatch surface (spec 08 §2) and gains the
record-only options. The recorded run is a **hermetic spawn**: the child
starts with `env_clear()`, stdin on the null device, the recorded cwd,
and only the environment the record constructs.

| input | pin |
|---|---|
| package | absolute path + SHA-256 + size (`replay-run`, `replay-input kind=artifact`) |
| argv | exact payload argv, one `replay-argv` record per element |
| cwd | absolute working directory (`replay-run`) |
| pinned env | `PATH`, the plan's handoff env (`TEBAKO_JAIL` and friends), and every `--env KEY=VALUE` pin (`replay-env`) |
| read-set | every `--input <path>` file: absolute path + SHA-256 + size (`replay-input kind=input`), plus digestable host reads observed in the journal slice the child appended (`replay-read`) |
| seeds | every `--seed KEY=VALUE` pin (exported to the child and recorded as `replay-seed`) |
| time source | one `replay-source axis=time` class: `none`, `frozen`, or `wall` |

**Host-bound variables are never inputs.** `HOME`, `TMPDIR`, `PWD`,
`TEBAKO_HOME` and `TEBAKO_JAIL_JOURNAL` are re-supplied fresh on every
run (record and replay) and cannot be pinned with `--env`/`--seed`.
The child gets the store's `TEBAKO_HOME` and the ledger's journal path so
its loader/driver decisions still land in the audit ledger; a payload
that makes its output depend on one of these host-bound values surfaces
as output drift, named.

`stdin` is the null device in both the recorded run and the replay: an
unrecorded stream is not an input.

### 2.2 The journal events

The ledger line grammar is spec 40 §2.1. Every free-form value in a
`replay-*` record is percent-encoded UTF-8 (safe bytes
`[A-Za-z0-9._~/-]`, everything else `%XX` uppercase) so a value can
never carry a space or newline; the record keys are:

```
<ts> event=replay-run    run=<id> v=1 package=<p> sha256=<hex> size=<n> cwd=<p>
<ts> event=replay-argv   run=<id> i=<n> value=<v>
<ts> event=replay-env    run=<id> key=<k> value=<v>
<ts> event=replay-input  run=<id> kind=artifact|input path=<p> sha256=<hex> size=<n>
<ts> event=replay-seed   run=<id> key=<k> value=<v>
<ts> event=replay-read   run=<id> path=<p> sha256=<hex> size=<n>
<ts> event=replay-source run=<id> axis=time|entropy|network class=<c> pinned=<true|false> [epoch=<n>] detail=<text>
<ts> event=replay-output run=<id> stream=stdout|stderr sha256=<hex> size=<n>
<ts> event=replay-output run=<id> kind=exit code=<i32>
```

The header, argv, env, input and seed records are appended **before**
the child starts; the read, source and output records are appended
**after** it exits. A run whose tail is missing (a crash mid-run) is an
**incomplete record**: replay refuses with a named error (exit 82),
never a partial replay.

A run id matches `[A-Za-z0-9][A-Za-z0-9._-]{0,63}`; recording a second
run under an existing id is refused by name (exit 82) — one id, one
record.

### 2.3 Recording options

| flag | meaning |
|---|---|
| `--record <run-id>` | record the run under `<run-id>`; the payload's exit code is the command's exit code |
| `--seed KEY=VALUE` | pin a seed input: exported to the child and recorded (`entropy` becomes `seeded`) |
| `--env KEY=VALUE` | pin an extra environment input (recorded as `replay-env`) |
| `--input <path>` | declare a host file the payload reads: absolute path + SHA-256 + size recorded (repeatable) |
| `--pin-time <t>` | pin `SOURCE_DATE_EPOCH=<t>` (+ `TZ=UTC`); `t` is unix seconds or RFC 3339 UTC; `time` becomes `frozen` |
| `--clock-free` | declare the payload reads no clock; `time` becomes `none` |
| `--entropy-free` | declare the payload reads no host entropy; `entropy` becomes `none` |
| `--network-free` | declare the payload performs no network I/O; `network` becomes `none` |
| `--hermetic` | shorthand: `--clock-free --entropy-free --network-free` (explicit `--pin-time`/`--seed` refine the axis) |

The record-only options are refused without `--record`; `--pin-time`
together with `--clock-free` is a usage error (64): one pins the epoch,
the other declares no clock read.

## 3. The source classes (the honesty law)

Determinism is a claim about inputs, and three input axes cannot be made
deterministic by tebako itself. Each is a class, named in the journal
and in the replay report:

| axis | classes | pinned | unpinned (default) |
|---|---|---|---|
| `time` | `none` (declared clock-free), `frozen` (`SOURCE_DATE_EPOCH` pinned), `wall` | `none`, `frozen` | `wall` |
| `entropy` | `none` (declared entropy-free), `seeded` (`--seed` pins), `host` | `none`, `seeded` | `host` |
| `network` | `none` (declared network-free), `unrestricted` | `none` | `unrestricted` |

**A declaration is never allowed to hide an observation.** After the
child exits, the recorder reads the journal slice the child appended and
overrides the declared class:

- any network event in the slice (`fetch`, `runtime-fetch-verified`,
  `key-retrieval`, `payload-installed`, any `jail-allow`/`jail-deny`
  with `peer=` or `op=connect`, …) or a network grant in the effective
  jail (`TEBAKO_JAIL` carries a `net:` directive) forces `network` to
  `unrestricted` (unpinned), detail naming the event or grant;
- any `op=read` jail record for an entropy node (`/dev/urandom`,
  `/dev/random`, `/proc/sys/kernel/random/uuid`) forces `entropy` to
  `host` (unpinned), detail naming the path — a seed pin does not
  neutralize a direct host-entropy read.

`frozen` means the payload's time inputs honour `SOURCE_DATE_EPOCH`
(`TZ=UTC`); tebako does not intercept wall-clock syscalls, so an
otherwise wall-clock-dependent payload surfaces as output drift, named.
`seeded` means randomness derived from the recorded seed pins; a direct
read of a host-entropy node is still observed and refused.

## 4. Replay (`tebako replay <run-id>`)

```
tebako replay <run-id> [--journal <path>] [--package <path>] [--json]
```

`--journal` reads a ledger other than the resolved `$TEBAKO_HOME/journal.log`
(so a clean host can replay from a copied ledger alone);
`--package` supplies the package bytes at a relocated path. `--json`
puts the `replay_report_schema: 1` document on stdout alone (the version
banner moves to stderr).

### 4.1 What the engine checks

In order, before any child is spawned:

1. **Record completeness** — the header, three source records, and the
   three outputs (stdout, stderr, exit) must be present. Missing tail:
   named error 82 (`incomplete record`).
2. **Journal damage** — unparseable ledger lines are a finding
   (`journal-damaged`, verdict `refused`), never silently skipped.
3. **Stochastic inputs** — every source with `pinned=false` is a named
   finding `stochastic-input` with `source_class` = `time` / `entropy` /
   `network`. The replay is **refused** without executing the payload.
4. **Artifact pin** — the package is resolved at `--package` when given,
   else at the recorded path. A missing file is `artifact-missing`; a
   digest mismatch is `artifact-drift`. Never a silent substitution.
5. **Read-set pins** — every `input` and `read` entry must exist and
   match its recorded SHA-256 (`input-missing` / `input-drift`).
6. **Working directory** — the recorded cwd must exist (`cwd-missing`).

The pins above are all **refusals** (verdict `refused`, exit 82); the
child is not executed because the run is no longer the recorded run.

When the pins hold, the engine spawns the package with the recorded
argv, cwd, pinned env, seeds and clock pin, the null stdin, and captures
stdout/stderr streams and the exit code. It compares SHA-256 and byte
count per stream and the exit code:

- all equal → verdict **`replayed`** (exit 0);
- any differ → verdict **`drifted`** (exit 82) with one finding per
  differing output (`output-drift` or `exit-drift`) and the `diff`
  array naming expected vs actual.

### 4.2 The report document (`replay_report_schema: 1`)

```json
{
  "replay_report_schema": 1,
  "run_id": "fixture-det",
  "verdict": "replayed",
  "journal": "/clean/home/journal.log",
  "package": {"path": "/work/pkg", "sha256": "…", "size": 412},
  "argv": ["a", "/work/in.txt"],
  "cwd": "/work",
  "env": [{"key": "PATH", "value": "…"}],
  "read_set": [
    {"kind": "artifact", "path": "/work/pkg", "sha256": "…", "size": 412},
    {"kind": "input", "path": "/work/in.txt", "sha256": "…", "size": 6}
  ],
  "seeds": [{"key": "TEBAKO_SEED", "value": "fixture-seed"}],
  "time_source": {"class": "frozen", "epoch": 1767225600, "detail": "…"},
  "sources": [
    {"axis": "time", "class": "frozen", "pinned": true, "detail": "…"},
    {"axis": "entropy", "class": "seeded", "pinned": true, "detail": "…"},
    {"axis": "network", "class": "none", "pinned": true, "detail": "…"}
  ],
  "outputs": [
    {"stream": "stdout", "expected_sha256": "…", "expected_size": 42,
     "actual_sha256": "…", "actual_size": 42, "match": true},
    {"stream": "stderr", "expected_sha256": "…", "expected_size": 0,
     "actual_sha256": "…", "actual_size": 0, "match": true}
  ],
  "exit_code": {"expected": 0, "actual": 0, "match": true},
  "diff": [],
  "findings": []
}
```

| key | meaning |
|---|---|
| `replay_report_schema` | 1 forever; additive-only |
| `run_id` | the recorded run's id |
| `verdict` | `replayed` (exit 0) · `refused` (not executed; exit 82) · `drifted` (executed, outputs differ; exit 82) |
| `journal` | the ledger file the replay read |
| `package` | resolved artifact path, recorded SHA-256 and size |
| `argv` / `cwd` | the recorded invocation |
| `env` / `seeds` | pinned environment and seed inputs, sorted by key |
| `read_set` | every pinned input entry: `kind` ∈ `artifact`/`input`/`read`, sorted by `(kind, path)` |
| `time_source` | `{class, epoch, detail}`; `epoch` is a number for `frozen`, else `null` |
| `sources` | the three axes in order `time`, `entropy`, `network`: `{axis, class, pinned, detail}` |
| `outputs` | `stdout` then `stderr`: expected and actual `sha256`/`size` and `match`; `actual_*` are `null` when not executed |
| `exit_code` | `{expected, actual, match}`; `actual` is `null` when not executed |
| `diff` | one `{stream, expected, actual}` per differing output (`stream` ∈ `stdout`/`stderr`/`exit`); empty on success and refusal |
| `findings` | `{code, source_class, detail}`; `source_class` is the axis for `stochastic-input`, `null` otherwise |

Finding codes: `stochastic-input`, `journal-damaged`, `artifact-missing`,
`artifact-drift`, `input-missing`, `input-drift`, `cwd-missing`,
`output-drift`, `exit-drift`.

## 5. Named errors and exit codes

| code | name | meaning |
|-----:|------|---------|
| 0 | — | `verdict: replayed` — all pins verified, outputs byte-identical |
| 82 | `EX_TEBAKO_REPLAY` | a replay finding: `stochastic-input`, drifted/missing pins, `output-drift`/`exit-drift`, journal damage, an incomplete or unknown run record, or a duplicate run id at record time (constant `tpkg::EX_TEBAKO_REPLAY`) |
| 64 | `EX_USAGE` | unknown flag, malformed run id, malformed `--seed`/`--env`/`--pin-time`, a record-only option without `--record`, `--pin-time` with `--clock-free` |
| 74 | `EX_TEBAKO_IO` | the journal cannot be read/written, the package cannot be spawned, or an `--input` file cannot be hashed at record time |

Every message names the file or pin and the remedy — never "invalid
input".

## 6. Evidence and conformance

The contract is locked by:

- unit tests in `crates/tebako-cli/src/replay.rs` (encoding round-trip,
  run-id grammar, source derivation and observation overrides, report
  shape);
- CLI e2e in `crates/tebako-cli/tests/replay.rs`: a fixture payload with
  deterministic output records, its journal is copied alone into a clean
  `TEBAKO_HOME`, and `tebako replay --json` re-executes it to
  byte-identical stdout/stderr/exit digests with the report naming the
  read-set, seeds and time-source class; an un-pinned time source refuses
  with `stochastic-input` / `source_class: time`; a declared-hermetic run
  whose appended journal shows network activity is overridden and refused
  with `source_class: network`; a changed un-pinned input surfaces as
  `drifted` with `output-drift` and a `diff` entry;
- the contract-suite conformance test
  `tests/contract/tests/replay_conformance.rs`, which runs a synthetic
  recorded run through `tebako_cli::replay` and locks the verdict
  document's key set, verdict vocabulary and finding vocabulary against
  `docs/spec/schemas/replay-report.yaml`;
- the arc close-out acceptance
  `crates/tebako-cli/tests/replay_anchor_closeout.rs`: one leg records a
  real payload run with pins (`--seed`, `--pin-time`, `--hermetic`),
  replays it from its journal alone proving byte-for-byte output
  equality (SHA-256 + byte count + exit code) and then anchors the
  recorded journal (`tebako audit --seal --anchor`) and proves a tampered
  journal segment fails `tebako audit --verify --anchor` with the named
  `altered` finding (exit 80). The anchor findings themselves (edit /
  delete / insert / anchor fork) are pinned by
  `crates/tebako-cli/tests/audit_anchor.rs`.

A recorded evidence run (run id + replay diff) lives in
`docs/replay-evidence.md`; the replay diff there is empty — the recorded
and replayed digests are equal byte-for-byte.

## 7. Scope and limits (what the replay engine does not claim)

- **No syscall-level instrumentation.** Wall clock, direct host-entropy
  reads and network I/O are declaration classes plus journal observation
  (the driver/preload's `jail-*` records); a payload that violates a
  declared `--clock-free`/`--entropy-free`/`--network-free` without
  emitting a journal record is caught only if its output depends on the
  violation — then it surfaces as `output-drift`, named, never silent.
  Kernel-level enforcement is out of scope for this spec.
- **Outputs are the process's bytes and exit code.** `stdout`, `stderr`
  and the exit code are the recorded outputs; files a payload writes are
  not snapshotted (the read-set pins inputs; a written artifact outside
  stdout/stderr is not a replay comparison in v1).
- **The read-set is declared or journal-observed.** `--input` files are
  pinned explicitly; host reads observed through the driver's `jail-*`
  records are hashed and pinned; arbitrary host reads of an un-instrumented
  process (a bare script package) are not intercepted — if they change
  and alter the output, the drift is named.
- **stdin is closed.** An interactive or piped stdin is not a recorded
  input; the recorded run and its replay both see the null device.
- **Artifact relocation** is `--package <path>` (SHA-256 verified against
  the record). The package must be available at the recorded path or the
  override; the content-addressed payload store is not yet consulted as a
  replay source, and no network is used to obtain it.
