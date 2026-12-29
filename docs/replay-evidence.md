# Deterministic replay — recorded evidence (spec 44)

This page records a real recorded run and its replay on a clean host —
the replay diff is empty and the run id is `evidence-replay-20261220`.
The fixture package is a deterministic `#!/bin/sh` payload (stdout,
stderr and exit 0); the recording pins the package, argv, cwd, an input
file, one seed and a frozen `SOURCE_DATE_EPOCH`. The journal is copied
**alone** into a fresh `TEBAKO_HOME` before the replay.

```sh
# fixture-pkg: prints argv=, input=, seed=, epoch= to stdout, to-stderr to stderr
$ tebako run work/fixture-pkg \
    --record evidence-replay-20261220 \
    --hermetic --pin-time 1767225600 \
    --seed TEBAKO_SEED=fixture-seed \
    --input work/in.txt -- work/in.txt alpha

$ cp record-home/journal.log clean-home/journal.log
$ TEBAKO_HOME=clean-home tebako replay evidence-replay-20261220 --json
```

The replayed report (`env` elided here — the real document carries the
pinned `PATH` value):

```json
{
  "replay_report_schema": 1,
  "run_id": "evidence-replay-20261220",
  "verdict": "replayed",
  "journal": "/tmp/tebako-replay-evidence-1268/clean-home/journal.log",
  "package": {
    "path": "/tmp/tebako-replay-evidence-1268/work/fixture-pkg",
    "sha256": "a69ffd5f3ebef682bf7784e2c7d7fd6bd8a030ac46c0a27f070a2d7f820e1165",
    "size": 260
  },
  "argv": [
    "/tmp/tebako-replay-evidence-1268/work/in.txt",
    "alpha"
  ],
  "cwd": "/private/tmp/tebako-replay-evidence-1268/work",
  "read_set": [
    {
      "kind": "artifact",
      "path": "/tmp/tebako-replay-evidence-1268/work/fixture-pkg",
      "sha256": "a69ffd5f3ebef682bf7784e2c7d7fd6bd8a030ac46c0a27f070a2d7f820e1165",
      "size": 260
    },
    {
      "kind": "input",
      "path": "/tmp/tebako-replay-evidence-1268/work/in.txt",
      "sha256": "9043236475b02762cd74eba04cb44780709fd22d386038a98a873de9b3b990b7",
      "size": 13
    }
  ],
  "seeds": [
    {
      "key": "TEBAKO_SEED",
      "value": "fixture-seed"
    }
  ],
  "time_source": {
    "class": "frozen",
    "epoch": 1767225600,
    "detail": "SOURCE_DATE_EPOCH=1767225600 pinned (TZ=UTC); wall-clock syscalls are not intercepted"
  },
  "sources": [
    {
      "axis": "time",
      "class": "frozen",
      "pinned": true,
      "detail": "SOURCE_DATE_EPOCH=1767225600 pinned (TZ=UTC); wall-clock syscalls are not intercepted"
    },
    {
      "axis": "entropy",
      "class": "seeded",
      "pinned": true,
      "detail": "seed pins: TEBAKO_SEED"
    },
    {
      "axis": "network",
      "class": "none",
      "pinned": true,
      "detail": "declared network-free (payload performs no network I/O)"
    }
  ],
  "outputs": [
    {
      "stream": "stdout",
      "expected_sha256": "b3bcf20caa10b495bb9ec67587c3e2ea3da7834e34a2d6dd108d310e1f5c9268",
      "expected_size": 65,
      "actual_sha256": "b3bcf20caa10b495bb9ec67587c3e2ea3da7834e34a2d6dd108d310e1f5c9268",
      "actual_size": 65,
      "match": true
    },
    {
      "stream": "stderr",
      "expected_sha256": "b6b2f61bd63b05e59a733e9a1aa53ff238af082e970e78e6dc9d55cebc393f06",
      "expected_size": 10,
      "actual_sha256": "b6b2f61bd63b05e59a733e9a1aa53ff238af082e970e78e6dc9d55cebc393f06",
      "actual_size": 10,
      "match": true
    }
  ],
  "exit_code": {
    "expected": 0,
    "actual": 0,
    "match": true
  },
  "diff": [],
  "findings": []
}
```

**Replay diff**: `[]` — stdout (65 bytes), stderr (10 bytes) and exit 0
are byte-identical (equal SHA-256 digests and byte counts). The payload's
stdout bytes independently hash to
`b3bcf20caa10b495bb9ec67587c3e2ea3da7834e34a2d6dd108d310e1f5c9268`.

## An un-pinned stochastic input is a named finding

Recording the same fixture without a declared time source (`--entropy-free
--network-free`, no `--pin-time`/`--clock-free`) produces run id
`evidence-replay-wall-20261220`. Replaying it on a clean home exits 82
and refuses to execute:

```json
{
  "run_id": "evidence-replay-wall-20261220",
  "verdict": "refused",
  "time_source": {
    "class": "wall",
    "epoch": null,
    "detail": "wall clock is not pinnable — pass --pin-time or --clock-free (or --hermetic) to declare the time source"
  },
  "findings": [
    {
      "code": "stochastic-input",
      "source_class": "time",
      "detail": "source class 'time' is unpinned (wall): wall clock is not pinnable — pass --pin-time or --clock-free (or --hermetic) to declare the time source"
    }
  ]
}
```

## Automated acceptance (CI)

This page's run is reproduced automatically by the workspace sweep:

- `crates/tebako-cli/tests/replay.rs::a_recorded_deterministic_run_replays_byte_identical_from_its_journal_alone`
  — records the deterministic fixture payload with pins (`--seed`,
  `--pin-time`, `--hermetic`, `--input`), copies its journal alone into
  a clean `TEBAKO_HOME`, replays it and asserts the report's stdout /
  stderr SHA-256 and byte-count digests and the exit code (`diff: []`,
  `findings: []`);
- `crates/tebako-cli/tests/replay_anchor_closeout.rs::recorded_run_replays_byte_identical_and_a_tampered_segment_fails_the_anchor_check`
  — the arc close-out: the same recorded run replays byte-for-byte
  (SHA-256 + byte count + exit code), the recorded journal is anchored
  with `tebako audit --seal --anchor`, and editing a recorded output
  digest fails `tebako audit --verify --anchor` with the named `altered`
  finding (exit 80);
- `crates/tebako-cli/tests/audit_anchor.rs` — the named anchor findings
  for an edited, deleted or inserted journal segment and a tampered
  anchor log (exit 80).

Run them with:

```sh
cargo test -p tebako-cli --test replay --test replay_anchor_closeout --test audit_anchor
```

Spec 44 §6 is the normative reference list for this evidence.
