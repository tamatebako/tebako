# 40 — The audit ledger: queries, the anchor, and the auditor's walk

**Status: SHIPPED.** The event vocabulary predates this spec (the
writers own their events, §2.3); this spec owns the READ contract and
the anchor: the filter grammar, the output documents, the chain, the
opt-in transparency-log anchor (§4.4–4.5, tebako#1269), the structured
per-call event record and its export/OpenTelemetry projection
(§5.2–5.4, tebako#1352), the named errors — and the walk an auditor
with no tebako knowledge follows to prove, offline, what ran on a host.

## 1. The ledger and its one job

Every tebako process writes one append-only line per decision worth
auditing into a single host-local file:

```
$TEBAKO_HOME/journal.log          (TEBAKO_JAIL_JOURNAL overrides the path)
```

The line shape is shared by both writers — the bootstrap (the loader's
fetch / verify / mount / exec decisions) and `tfs::journal` (the
driver's and preload's policy, VFS, overlay and decrypt decisions):

```
<unix seconds> event=<name> <key>=<value> …
```

The ledger answers exactly one question — **"what ran here, and why did
it run?"** — for one host, from one file, with no network and no other
tebako artifact. It is not aggregated, not sharded, not rotated by the
tools (an operator may rotate it; `--seal` before rotation is the
discipline that keeps the seam auditable).

**The read-only law.** A query (`tebako audit …` without `--seal`)
creates nothing, appends nothing, stamps nothing, migrates nothing. It
runs on a host whose `~/.tebako` was written by an older tebako, and it
must not move that store's layout forward on the way in. The single
writing verb is `--seal`, and the only files it writes are the seal
beside the journal (§4) and, when `--anchor <log>` is given, the
transparency anchor log (§4.4).

## 2. Reading rules (normative)

### 2.1 Line grammar

- The first space-delimited token is the timestamp: unix seconds,
  decimal. `0` is legitimate (a clock failure never fails the audited
  operation).
- Every following token is `key=value`, split at the FIRST `=`, so a
  value may itself contain `=` (URLs with query strings, base64).
- A token that carries no `=` CONTINUES the previous value, joined by
  one space. Writers record paths, and paths contain spaces: a
  legitimate `path=/a b/c` must not turn into damage. A leading token
  without `=` before any key exists is damage.
- `event=` is the required key: a line without it, or with an
  unreadable timestamp, is `malformed` (§2.2).
- A trailing newline terminates the record; a final record without one
  is still a record (the bytes are the record).
- Duplicate keys: the FIRST statement stands (§5's `fields_map_rule`) —
  a writer's second mention of a key never retroactively rewrites what
  it already said.

### 2.2 Damage is surfaced, never swallowed

A line that does not parse is a `malformed` record: it is counted,
carries its 1-based line number, and appears in the JSON document's
`malformed` array with its raw bytes. A ledger that quietly drops what
it cannot read is worse than one that admits damage. A query's exit
code stays 0 for malformed lines unless `--strict` is given (§6) — the
default posture is "show me everything, including the damage", because
an operator diagnosing a host should not have to guess what was hidden.

A malformed line is still a LINE: it occupies its position in the file
and it is covered by the anchor's chain exactly like a readable one (a
deleted line moves every later record, readable or not). "Record" and
"line" are therefore interchangeable in the anchor's vocabulary (§4).

### 2.3 The vocabulary (by the question it answers)

The writers own their event names — this table is the census, and it
exists so an auditor can phrase a filter. It is not exhaustive: an
unknown `event=` value is a first-class record, filterable like any
other (forward compatibility is the point of a ledger).

| question | events |
|---|---|
| What did we fetch, and from where? | `fetch`, `delta-fetch`, `mirror-materialized`, `payload-mirror-served`, `bundle-staged`, `runtime-warm`, `key-retrieval` |
| Did it verify, and against what? | `runtime-fetch-verified`, `runtime-index-verified`, `bundle-fetch-verified`, `bundle-fetch-unverified`, `payload-signature-trusted`, `bundle-trusted-root`, `bundle-trusted-forwarded`, `legacy-unsigned-accepted`, `unsigned-runtime-fetch`, `trust-bridge-java-gap`, `key-retrieval-failed` |
| What got installed, bound or retired? | `payload-installed`, `payload-uninstalled`, `runtime-own-install`, `runtime-own-shim`, `origin-rebind`, `trusted-key-removed`, `trust-ca-added`, `trust-ca-removed`, `registry-row-retired`, `registry-key-pinned`, `bundle-installed`, `bundle-upgrade`, `bundle-rollback`, `advisory-applied` |
| What was mounted and composed? | `composition`, `overlay`, `decrypt`, `lazy-seed`, `lazy-fallback`, `slice-augment`, `slice-overlap`, `slice-skip`, `visibility` |
| What was resolved and executed? | `runtime-edge-resolved`, `provider-runtime-resolved`, `executable-edge-resolved`, `unlocked-pick`, `spawn-shim-note` |
| What did the policy decide? | `jail-deny`, `jail-allow`, `vfs-deny`, `vfs-write`, `lib-load`, `network-config` |
| What did a press decide? | `press-sign-opt-out`, `stale-registry-serve`, `edge-platform-skip` |
| What was published, and by whom? | `payload-published` — one record per completed `tebako publish`, carrying `name`, `version`, `release`, the artifact count, the signer's keyid (`-` when unsigned), and the provenance statement's digest (tebako#1165); the publish seals the journal over the record, so the row an auditor reads is anchored by construction |
| What did a run record for replay? | `replay-run`, `replay-argv`, `replay-env`, `replay-input`, `replay-read`, `replay-seed`, `replay-source`, `replay-output` — the recorded-run vocabulary `tebako run --record <run-id>` writes and `tebako replay <run-id>` reads (spec 44 §2.2; schema `replay-report.yaml`) |
| What did the MCP gateway call? | `mcp-call` — one record per well-formed call the agent gateway made: `tool`, `payload`, `version`, `digest` (the `.tfs` sha256), `policy` (the `TEBAKO_JAIL` spec applied), `source`, `limits` (the composed resources spec), `exit`, `duration_ms`, `outcome` (`executed` / `refused` / `failed`), `error` (the named code or `-`), `agent` (the `TEBAKO_AGENT_ID` identity or `-`), `credential` (the credential's sha256 fingerprint or `-`), `decision` (`allow` / `deny`), `reason` (the refusal class: `allowlist`, `bounds`, `revoked`, `halted`, `credential`, `identity`, `policy`, `unknown-tool`, `io`, `plan`, `trust`; `-` when allowed) (spec 46 §7, spec 51 §5; schema `mcp-gateway.yaml`) |
| Who was the agent authority changed for? | `agent-revoke`, `agent-restore`, `agent-halt`, `agent-resume` — one record per operator control action (`tebako agent revoke|restore|halt|resume`): `agent` (the identity, absent for the global halt/resume), `reason` (the operator's reason token or `-`) (spec 51 §6) |
| What did a run prove? | `run-receipt` — one signed record per `tebako run --airgap` / `--receipt` (§4.6, tebako#1397): `argv`, `package` + `package_sha256` + `package_bytes`, `runtime_ref` + `runtime_sha256`, `jail` + `jail_sha256`, `profile` + `profile_sha256`, `exit_code`, `stdout_sha256`/`stdout_bytes`, `stderr_sha256`/`stderr_bytes`, `airgap`, `key`/`sig` |

## 3. The query surface

```
tebako audit [filters] [--journal <path>] [--count]
             [--json [--follow] | --json-doc] [--strict]
tebako audit export [filters] [--journal <path>] [--format jsonl|otlp-json|cef]
             [--out <file>] [--send] [--otel-endpoint <url>] [--strict]
tebako audit verify [--journal <path>] [--json] [--strict] [--anchor <log>]
tebako audit report [--format json|html|txt] [--since <t>] [--until <t>]
                    [--agent <id>] [--anchor <log>] [--out <file>]
                    [--journal <path>] [--strict]
                    [--key <keyid> | --key-file <path>]
                    [--pqc-key <keyid> | --pqc-key-file <path>]
tebako audit report verify <report-file> [--json]
```

### 3.1 Filters

| flag | meaning |
|---|---|
| `--since <t>` | keep records with `ts >= t`. `t` is unix seconds or RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SSZ`). |
| `--until <t>` | keep records with `ts <= t`. Same grammar. |
| `--event <e>[,<e>…]` | keep records whose `event=` is one of the listed names. Repeatable; the union of all occurrences. Exact match, never a prefix. |
| `--artifact <needle>` | keep records whose body (everything after the timestamp) CONTAINS `needle` — the artifact reference as the writer recorded it: a payload name, a version, a sha256, a URL fragment. Case-sensitive, documented as a substring so nobody mistakes it for a structured field. |
| `--tail <n>` | after filtering, keep only the last `n` records. |
| `--journal <path>` | read this journal file instead of the resolved store journal (`TEBAKO_JAIL_JOURNAL`, `$TEBAKO_HOME/journal.log`). Applies to query, `export` and `verify`; the seal/anchor files remain derived from the chosen journal's path. |

Filters compose with AND across flags, OR within `--event`. No filter
means the whole ledger. A time filter's grammar is exact: local time is
never inferred, because a silently shifted window is a silently wrong
answer.

`--seal` takes NO filters (an anchor covers the whole file or it is not
an anchor) and `--seal` with `--verify` is refused by name: one writes,
the other checks.

### 3.2 Output

**Default (line mode).** The matching records, verbatim — the ledger's
own bytes, in file order — so a reader can pipe them to `sha256sum` and
compare against a seal. A one-line summary (`N of M record(s)`) goes to
STDERR, never into the stream: the stdout of a query is a ledger
excerpt, not a report about one.

**`--count`.** Exactly the match count on stdout, nothing else.

**`--json`.** The structured event records (§5.2), one compact JSON
object per line (JSONL), in file order, on stdout alone; the version
banner moves to stderr, like every other machine contract in this
toolchain. A malformed journal line is not a record: it is skipped with a
note on stderr (`--strict` turns it into the exit-80 finding, §2.2). The
same journal always produces byte-identical JSONL.

**`--json --follow`.** After the existing matching records, tail the
journal and stream each record whose line is completed after startup,
until the process is interrupted (SIGINT). A line is emitted only once
its terminating newline is present, so a half-written append never yields
a torn record. The poll interval is 100 ms (no busy spin); the reader
holds only the complete new bytes of the current poll and restarts from
the top if the file shrinks (an operator's rotation). `--follow` takes
`--json` and no `--count`, `--seal`, `--verify` or `--json-doc`.

**`--json-doc`.** The `audit_schema: 1` document (§5.1) on stdout alone —
the document spelling a plain query had under `--json` before the JSONL
record stream (tebako#1352). `--verify --json` and `--seal --json` still
emit their `audit_schema: 1` documents unchanged. `--json` together with
`--json-doc` is a named usage error.

**`tebako audit export`.** The §5.3 export surface: the same filter
grammar and `--journal`, written as JSONL or as an OTLP/HTTP JSON traces
payload, to stdout or `--out <file>`. Export is local-only unless
`--send` or `--otel-endpoint <url>` explicitly opts into an HTTP POST
(the endpoint is the flag or `TEBAKO_OTEL_ENDPOINT`). Setting
`TEBAKO_OTEL_ENDPOINT` alone sends nothing.

File order is preserved in every mode. A ledger's order IS evidence;
re-sorting it would destroy the only thing the file cannot be rebuilt
without.

## 4. The anchor: tamper evidence

An append-only file with no anchor proves nothing — anyone can edit a
line, or delete a run's records entirely, and the file still looks like
a ledger. The anchor is a chained digest, sealed on demand and verified
on demand, stored BESIDE the journal it covers and named by it:

```
<journal>.seal          e.g. $TEBAKO_HOME/journal.log.seal
```

Beside, not inside: the journal stays a pure record stream, every
reader of it keeps working, and an explicit `TEBAKO_JAIL_JOURNAL`
override carries its seal along instead of splitting the pair across
two homes.

### 4.1 The chain

```
h_0   = SHA-256("tebako-ledger-v1\n")                      (32 bytes)
h_i   = SHA-256(h_{i-1} ‖ line_i)                          (32 bytes)
```

where `‖` is byte concatenation of the raw 32-byte digest with the
line's exact bytes INCLUDING its terminating newline. Any edit, any
deletion, any insertion shifts every subsequent digest — the anchor's
whole value is that it cannot be recomputed without re-sealing, and a
re-seal is itself a new record (§4.3).

The terminator is normalized: a final record whose newline an editor
added or stripped is the same ledger. That one cosmetic difference is
the only edit the anchor does not report, and it is reported as nothing
because it changes nothing an auditor reads.

### 4.2 Seal records

One line per seal, appended to the seal file:

```
<unix seconds> head=<sha256 hex> lines=<n> key=<keyid hex|-> sig=<hex|->
```

- `head` — the chain digest over the journal's first `lines` lines.
- `lines` — how many lines the seal covers (the file's state at seal
  time; later lines are the unsealed tail).
- `key` / `sig` — the seal's authenticity. When a signing key is
  available (the machine's press-local key, spec 09), the canonical
  payload

  ```
  tebako-ledger-seal-v1\n<head>\n<lines>\n<ts>\n
  ```

  is signed detached (OpenPGP — the one mechanism this project uses) and
  `sig` carries the armored signature hex-encoded. With no key, both
  fields are `-`.

**The unsigned seal is honest about what it is.** It detects edits (a
changed line no longer hashes to the sealed head) but not forgery
(somebody with write access can rewrite the log and re-seal). The verb
says so on stderr every time it writes one:

```
tebako: WARNING: ledger sealed WITHOUT a signature — this detects
edits, not forgery (configure a key with 'tebako keys')
```

A signed seal, verified against the trusted keyring or a pinned key, is
the enterprise answer.

A seal that cannot be produced because the key store refuses is a LOUD
unsigned seal, never a failed seal: an unanchorable ledger is worse than
an unsigned anchor. A `TEBAKO_SIGN` that is not a boolean is a named
usage error, never a silent choice.

### 4.3 Verification

```
tebako audit --verify [--json] [--strict] [--journal <path>]
tebako audit verify [--journal <path>] [--json] [--strict] [--anchor <log>]
```

The `verify` subcommand is the same verifier in subcommand spelling
(tebako#1352). On success its human view opens with an `OK:` summary
(`OK: <journal>: sealed over N record(s), M unsealed (signature …)`); a
tamper or anchor-integrity failure names the finding (`altered`,
`removed`, `anchor-seq-gap`, …) in its error message and exits 80
(71 for the signature class).

- Recompute the chain over the WHOLE journal and compare it against the
  seals. The LAST seal speaks for the file; the earlier ones LOCATE the
  damage.
- Walking the seals in order: the newest seal whose recomputed chain
  still matches marks the end of the known-good prefix, and the first
  seal after it names the interval that changed. That interval —
  `[known_good+1, failing.lines]`, 1-based and inclusive — is what the
  report prints, because "records 411–812 changed" is actionable and "the
  head differs" is not.
- A seal covering more lines than the file holds is not a prefix
  mismatch but a REMOVAL: the report says records are gone, and names the
  same interval.
- Three outcomes: `sealed` (the last seal matches), `tampered` (it does
  not, or a signed seal's signature does not validate → exit 80),
  `unsealed` (no seal file: named, exit 74, with the remedy — "run
  `tebako audit --seal`").
- A signed seal's signature is checked against the trusted keyring and
  the pinned trust store. An unknown signer is reported as `unknown-key`
  and the outcome stays `sealed` (the chain matched) with the
  authenticity gap NAMED, never quietly upgraded. An invalid signature
  is `tampered`, whatever the chain says — a valid chain under a forged
  seal is exactly what a re-seal looks like.
- A seal file with an unparseable line is a finding (exit 80), never a
  skipped line: corrupting the anchor is an attacker's first move, so
  damage there is never noise.

### 4.4 The transparency anchor

The seal beside the journal detects edits, but a re-seal is itself a new
record: whoever can write the journal can rewrite it and seal it again,
and an unsigned seal says so. Deep hermeticity adds an **opt-in,
append-only anchor log**: a plain file path supplied with
`--anchor <log>`, with no default service, no resolution dependency and
no network — it works offline, with a path, on whatever medium the
operator chooses to publish. The journal's line grammar (§2.1) is
untouched: checkpoints live in the seal and the anchor log, never in
the record stream.

One head record per line, in `seq` order, extending spec 41 §4's
head-record shape with the journal's chain digests:

```
<seq> ts=<unix> root=<sha256 hex> lines=<n> head=<sha256 hex> prev=<sha256 hex|-> key=<keyid hex|-> sig=<hex|->
```

- `seq` — 0, 1, 2, …; strictly increasing, contiguous from 0. A gap or a
  log that does not start at 0 is named (`anchor-seq-gap`).
- `ts` — unix seconds the checkpoint was taken (the same timestamp as
  the seal record from the same `--seal --anchor` run).
- `root` — the RFC 6962 Merkle root (spec 41 §3) over the journal's
  first `lines` raw line bytes: `leaf(line_i) = SHA-256(0x00 ‖ line_i)`
  (line bytes without the terminating newline), `node(l, r) =
  SHA-256(0x01 ‖ l ‖ r)`, empty = `SHA-256("")`. An auditor recomputes
  it from the journal itself; no leaf set needs to be stored.
- `head` — the §4.1 chain head over the same first `lines` lines.
- `lines` — how many journal lines the checkpoint covers. Monotonic
  non-decreasing: a decrease is `anchor-rollback` (a journal cannot
  shrink under one anchor log; rotation starts a new anchor log).
- `prev` — the previous head's `root` (`-` for `seq 0`); a mismatch is an
  `anchor-fork` (spec 41 §4's chain law).
- `key` / `sig` — the checkpoint's authenticity. When a signing key is
  available (the same press-local key that signs the seal, spec 09), the
  canonical payload

  ```
  tebako-journal-anchor-1\n<seq>\n<ts>\n<root>\n<lines>\n<head>\n<prev>\n
  ```

  is signed detached (OpenPGP) and `sig` carries the armored signature
  hex-encoded; with no key, both fields are `-`. An unsigned anchor
  heads the log honestly: it binds journal edits to the anchor, but the
  anchor log itself can be rewritten. The verb adds a warning on stderr
  when it writes an unsigned checkpoint.

The anchor log is written by `tebako audit --seal --anchor <log>`: it
writes the seal record (§4.2) and appends exactly one head covering the
same state (same `ts`, `head`, `lines`, plus `root`). A missing log is
created at `seq 0` / `prev=-`; a damaged, forked, gapped or rolled-back
log is refused by name (exit 80), never silently extended. `--anchor`
attaches only to `--seal` or `--verify`; a plain query with `--anchor`
is a usage error (64), and `--seal` together with `--verify` stays
refused.

### 4.5 Anchored verification

```
tebako audit --verify --anchor <log> [--json] [--strict]
```

In anchored mode the local seal file is **not read**: trust rests on
the anchor log's checkpoints, so an auditor verifies a journal against
the anchored checkpoint without trusting the operator's local seal
file (and without needing it at all).

- First verify the anchor log itself: every line parses (a damaged line
  is `anchor-malformed`, exit 80, never skipped), `seq` is contiguous
  from 0 (`anchor-seq-gap`), `prev` links to the previous `root`
  (`anchor-fork`), `lines` never decreases (`anchor-rollback`), and the
  newest head's signature is checked against the trusted keyring and
  the pinned trust store. An unknown signer is reported as `unknown-key`
  and the chain verdict stands (never quietly upgraded). A torn
  signature slot or an invalid signature is `anchor-signature-invalid`
  and takes the signature class (exit 71, spec 41 §7).
- Then verify the journal against the checkpoints in order: the newest
  checkpoint speaks for the file and earlier checkpoints locate the
  damage. A checkpoint matches when `lines <= total`, its recomputed
  chain head equals `head`, and its recomputed RFC 6962 root equals
  `root`. The newest matching checkpoint marks the end of the known-good
  prefix; the first failing checkpoint names the interval
  `[known_good+1, failing.lines]`, 1-based and inclusive (or
  `[total+1, failing.lines]` when the journal is shorter than the
  checkpoint).
- Findings are named in `verify.finding` (and `verify.anchor.finding`):
  `null` when the outcome is `sealed`; `altered` when a covered segment
  was edited or an insertion shifted it; `removed` when the anchored
  checkpoint covers more lines than the journal holds (records deleted);
  or an `anchor-*` finding when the anchor log is at fault. An edit and
  an insertion inside a covered prefix are not separable from the chain
  alone without the original bytes; both are `altered`, and the
  divergence interval names where the change is.
- A journal with records appended after the newest checkpoint is
  `sealed` with the unsealed tail reported, exactly as §4.3.
- A missing anchor log is exit 74 with the remedy (`tebako audit --seal
  --anchor <log>` on the host that sealed it); an empty anchor log is
  `anchor-empty`, exit 80.

## 4.6 Sealed run receipts (tebako#1397)

`tebako run --airgap` (and `TEBAKO_AIRGAP=1`) runs the payload in the
enforced network-deny mode and records a sealed run receipt; `tebako run
--receipt` records the same receipt without enabling air-gap mode. A
receipt is one `event=run-receipt` journal line (a first-class record
under §2.1), carrying:

| field | meaning |
|---|---|
| `argv` | the payload argv as a compact JSON array with spaces/control chars `\uXXXX`-escaped (the line stays one token) |
| `package` / `package_sha256` / `package_bytes` | the executed package path (percent-encoded), its sha256 and size |
| `runtime_ref` / `runtime_sha256` | the package's runtime ref and its locked runtime digest pin (`-` when absent) |
| `jail` / `jail_sha256` | the effective `TEBAKO_JAIL` spec (percent-encoded) and the sha256 of its bytes (`-` when no policy applied) |
| `profile` / `profile_sha256` | the kernel-hardened profile name when applied (`kernel`) and the sha256 of that name, else `-` |
| `exit_code` | the child's exit code (128+signal for a signal death) |
| `stdout_sha256` / `stdout_bytes`, `stderr_sha256` / `stderr_bytes` | each captured stream's sha256 and byte count (bytes are still echoed to the caller) |
| `airgap` | `true` under `--airgap` / `TEBAKO_AIRGAP=1`, else `false` |
| `key` / `sig` | the signer keyid and the detached armored signature (hex) over the canonical payload below; `-`/`-` when unsigned |

The canonical signed payload is `tebako-run-receipt-v1` followed by one
value per line in field order (ts, argv, package, package_sha256,
package_bytes, runtime_ref, runtime_sha256, jail, jail_sha256, profile,
profile_sha256, exit_code, stdout_sha256, stdout_bytes, stderr_sha256,
stderr_bytes, airgap, key). The press-local key signs it (spec 09; the
`TEBAKO_SIGN=0` opt-out is loud, exactly as with the seal), and the key is
registered in the store's trusted keyring. After the receipt line is
appended the journal is sealed with the same writer `tebako audit --seal`
uses, so the receipt is anchored by construction and the chain (§4.1)
covers it.

Named errors (exit 74): no journal path resolves, the journal cannot be
opened/appended, the seal cannot be written, or signing with a present key
fails — a receipt that cannot be anchored or written never fakes success.
The child's own output and exit code are still delivered; the receipt
failure is reported by name and takes the exit.

## 5. The JSON contracts

### 5.1 The query and verify document (`audit_schema: 1`)

The `--json-doc` query form, and the `--verify --json` / `--seal --json`
documents, are this shape (normative for `audit_schema: 1`; the schema
card is `docs/spec/schemas/audit-ledger.yaml`):

```json
{
  "audit_schema": 1,
  "journal": "/home/u/.tebako/journal.log",
  "matched": 3,
  "total": 812,
  "records": [
    {"line": 12, "ts": 1761000000, "event": "fetch",
     "fields": {"origin": "…", "sha256": "…"}, "raw": "…"}
  ],
  "malformed": [{"line": 411, "raw": "…"}],
  "verify": {
    "outcome": "sealed",
    "seal_ts": 1761000123,
    "sealed_lines": 812,
    "head": "…",
    "tail": 0,
    "divergence": null,
    "finding": null,
    "signer": "abcdef0123456789",
    "signature": "valid",
    "detail": "the chain matches the signed seal of …",
    "anchor": {
      "anchor_schema": 1,
      "log": "/home/u/.tebako/journal.anchor.log",
      "checkpoints": 2,
      "seq": 1,
      "ts": 1761000123,
      "root": "…",
      "lines": 812,
      "head": "…",
      "prev": "…",
      "sound": true,
      "signature": "valid",
      "finding": null,
      "detail": "the journal matches anchored checkpoint 1 …",
      "problems": []
    }
  }
}
```

| field | meaning |
|---|---|
| `matched` / `total` | records selected by the filters, and lines the file holds |
| `records[].fields` | the record's `k=v` tokens as a map, first-wins on duplicate keys |
| `records[].raw` | the record's exact bytes without the newline |
| `malformed[]` | unparseable lines, always present (empty array when clean) |
| `verify` | `null` for a query; the object above for `--verify`; absent for `--seal`, whose document carries `seal` instead |
| `verify.divergence` | `{"from_line": N, "to_line": M}` when the outcome is `tampered`, else `null` |
| `verify.finding` | named finding (§4.5): `null` when sealed; `altered` / `removed`; or an `anchor-*` finding |
| `verify.anchor` | `null` for an unanchored verify; the anchor document (`anchor_schema: 1`) for `--anchor`: `{anchor_schema, log, checkpoints, seq, ts, root, lines, head, prev, sound, signature, finding, detail, problems}` |
| `seal` (on `--seal`) | `{path, ts, head, lines, signer}` — `signer` is `null` when unsigned |
| `anchor` (on `--seal`) | `null` unless `--anchor` is given; then `{anchor_schema: 1, log, seq, ts, root, lines, head, prev, signer}` — the appended checkpoint head |

`records` is capped by `--tail` and by the filters; `total` always
reports the file, so a filtered document can never be mistaken for the
whole ledger. `audit_schema` is 1 forever: extensions add keys, never
retype or rename one.

### 5.2 The structured event record (`audit-event`, `schema_version: 1`)

`tebako audit --json` (and `--json --follow`, and `tebako audit export
--format jsonl`) project each journal line into one JSON object, one per
line. The journal remains the source of truth: the record is a read-only
projection of the §2.1 line grammar — nothing is written back, and the
writers keep their event vocabulary (§2.3). The schema card is
`docs/spec/schemas/audit-event.yaml`; the projector is
`crates/tebako-cli/src/audit_event.rs`.

Every key below is ALWAYS present; an unavailable scalar is `null` and an
unavailable list is `[]`. Keys are emitted in this order:

```json
{"schema_version":1,"timestamp":"2025-10-20T22:40:00Z","unix":1761000000,
 "event":"denial","journal_event":"jail-deny",
 "journal_id":"<64 hex>","journal_line":3,
 "actor":{"name":null,"pid":null,"uid":null},
 "parent":{"name":null,"pid":null},
 "tool":{"name":null,"version":null,"digest":null},
 "runtime":{"engine":null,"version":null,"digest":null},
 "argv":[],
 "policy":{"jail":null,"resources":null},
 "mounts":[],
 "exit":{"code":null,"name":null},
 "duration_ms":null,
 "signature":{"state":"unknown","signer":null},
 "detail":{"path":"/etc/shadow","op":"read","source":"policy.yaml"}}
```

| field | meaning |
|---|---|
| `schema_version` | `1` forever — extensions add keys, never retype or rename one |
| `timestamp` / `unix` | the journal timestamp as UTC RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`) and unix seconds |
| `event` | the canonical event class (§ below); unknown journal events are `other` |
| `journal_event` | the raw `event=` token from the line |
| `journal_id` | stable content id: SHA-256 hex of the line's exact bytes (newline excluded) — stable across runs and re-exports; the MCP record-id integration (follow-up) and OTLP ids derive from it |
| `journal_line` | the line's 1-based line number |
| `actor` / `parent` | `name`, `pid`, `uid` from `actor`/`pid`/`uid` and `name`/`ppid` when the line carries them |
| `tool` | `name` (`name`/`payload`/`tool`), `version` (`version`/`tool_version`), `digest` (`sha256`/`digest`) |
| `runtime` | `engine` (`engine`/`runtime_engine`), `version` (`lang_version`/`runtime_version`), `digest` (`runtime_sha256`/`runtime_digest`/`image_sha256`) |
| `argv` | the `argv` (or `args`) field — a JSON string array when it begins with `[`, otherwise whitespace-split tokens; redacted per §5.4 |
| `policy` | `jail` (`jail`/`jail_policy`/`policy`/`mode`) and `resources` (`resources`/`resource_policy`, else `bound=<b> value=<n>` when the line carries both) |
| `mounts` | `mounts` (comma-separated) or `mount`/`mount_point` |
| `exit` | `code` (`exit_code`, or a numeric `exit`), `name` (`exit_name`, or a non-numeric `exit`) |
| `duration_ms` | `duration_ms`/`dur_ms` |
| `signature` | `state` (`signed`/`unsigned`/`unverified`/`invalid`/`unknown`) derived from the event and `signature`/`signer` fields; `signer` when not `-` |
| `detail` | every journal field not consumed by the mapped keys above (after redaction and env-value removal), sorted by key |

The canonical `event` classes and the raw journal events that map to
them (the census grows by additions; an unknown event is `other`):

| class | journal events |
|---|---|
| `dispatch` | `dispatch`, `spawn-shim-note`, `unlocked-pick`, `runtime-edge-resolved`, `executable-edge-resolved`, `provider-runtime-resolved`, and `shim-*` |
| `start` | `start`, `exec`, `launch` |
| `run` | `run-receipt` |
| `exit` | `exit`, `run-exit` |
| `denial` | `jail-deny`, `vfs-deny`, `quota-exceeded` |
| `resource-kill` | `jail-resource` with `op=kill` |
| `fetch` | `fetch`, `delta-fetch`, `mirror-materialized`, `payload-mirror-served`, `bundle-staged`, `runtime-warm`, `lazy-fallback` |
| `verify` | `runtime-fetch-verified`, `runtime-index-verified`, `bundle-fetch-verified`, `bundle-fetch-unverified`, `payload-signature-trusted`, `legacy-unsigned-accepted`, `unsigned-runtime-fetch`, `v2-trusted*`, `v2-slots-verified`, `v2-slots-cache-hit`, `v2-unverified-accepted`, `pqc-*` |
| `trust` | `key-retrieval`, `key-retrieval-failed`, `trusted-key-removed`, `trust-ca-added`, `trust-ca-removed`, `bundle-trusted-root`, `bundle-trusted-forwarded`, `trust-bridge-java-gap` |
| `install` | `payload-installed`, `payload-uninstalled`, `runtime-own-install`, `runtime-own-shim`, `profile-applied`, `origin-rebind`, `registry-row-retired`, `registry-key-pinned`, `yank-refused`, `yank-skip`, `yank-bypass`, `yank-installed-warning`, `stale-registry-serve`, `registry-chase`, `runtime-source-registry*`, `runtime-source-shadow`, `edge-platform-skip`, `bundle-installed`, `bundle-upgrade`, `bundle-rollback`, `advisory-applied` |
| `mount` | `composition`, `overlay`, `decrypt`, `lazy-seed`, `slice-augment`, `slice-overlap`, `slice-skip`, `visibility`, `layout-grant` |
| `policy` | `jail-allow`, `vfs-write`, `lib-load`, `network-config`, `press-sign-opt-out`, `jail-resource` (other `op`) |
| `publish` | `payload-published` |
| `replay` | `replay-*` |
| `other` | anything else |

### 5.3 Export and OpenTelemetry mapping

```
tebako audit export [filters] [--journal <path>]
                    [--format jsonl|otlp-json] [--out <file>]
                    [--send] [--otel-endpoint <url>] [--strict]
```

- `--format jsonl` (default) emits the §5.2 record lines; `--format
  otlp-json` emits an OpenTelemetry OTLP/HTTP JSON traces payload;
  `--format cef` emits one ArcSight CEF line per record for
  SIEM/SOAR ingestion (spec 51 §5):
  `CEF:0|Tebako|tebako|<version>|<event>|<event> <decision|class>|<severity>|<extensions>`.
  A tool-call (`mcp-call`) line carries `suser=<agent>` and
  `suid=<credential fingerprint>`, `act=<tool>`, `outcome=<allow|deny>`
  (`cs4Label=decision cs4=…`), `reason=<class>` (`cs5Label=reason
  cs5=…`), `cs1Label=event cs1=mcp-call`, `cs2Label=tool cs2=<tool>`,
  `cs3Label=agent cs3=<agent>`, `cs6Label=journal_id cs6=<journal_id>`,
  `cs7Label=signature cs7=<signature state>`, plus `rt` (unix millis),
  `exit`, `error`, `duration_ms`; severity is 3 (allow/other), 7 (deny),
  8 (failed spawn, denial class, resource-kill, invalid signature).
  Header fields escape `|`/`\`; extension values escape `=`/`\` and
  turn whitespace into `_` so one record stays one syslog line. The same
  redaction policy (§5.4) applies as for JSONL and OTLP.
  `--out <file>` writes the payload to a file (stdout stays empty); no
  `--out` prints it to stdout, which is a machine contract (banner on
  stderr).
- **The exporter is opt-in and never the default network.** `export` is
  local-only. An HTTP POST happens only with `--send` (endpoint from
  `--otel-endpoint` or `TEBAKO_OTEL_ENDPOINT`) or with an explicit
  `--otel-endpoint <url>`. Setting `TEBAKO_OTEL_ENDPOINT` without `--send`
  sends nothing. `--send` with no endpoint is a named usage error (64);
  `--send` with `--format jsonl` or `--format cef` is refused (use `otlp-json`).
- The POST is in-process through `tebako-http` (`POST` with
  `Content-Type: application/json`, https or loopback http — no shell,
  no external collector dependency). A transport failure or non-2xx
  answer is a named IO error (exit 74) naming the endpoint and status;
  the local export has already been written/printed and the journal is
  untouched.
- **OTLP mapping** (one span per record):
  - resource attributes `service.name=tebako` and `service.version=<the
    CLI version>`; instrumentation scope `tebako.audit`, version `1`;
  - span name `tebako.<event class>` (`tebako.dispatch`,
    `tebako.denial`, `tebako.resource-kill`, `tebako.exit`, …), kind 1
    (INTERNAL);
  - `traceId` = the first 32 hex chars of `journal_id`, `spanId` = chars
    33–48 — deterministic, so a re-export of the same journal produces
    the same ids;
  - `startTimeUnixNano` = `unix × 10⁹`, `endTimeUnixNano` = start +
    `duration_ms × 10⁶` (`duration_ms` null ⇒ same as start);
  - attributes: every record field as `tebako.<field path>`
    (`tebako.event`, `tebako.journal_id`, `tebako.tool.name`,
    `tebako.policy.jail`, `tebako.detail.path`, …); null fields omitted;
    `argv` and `mounts` as string `arrayValue`s; ints as OTLP `intValue`
    decimal strings;
  - `status.code` = 2 (ERROR) for the `denial` and `resource-kill`
    classes, a non-zero `exit.code`, or `signature.state = invalid`;
    otherwise 0 (UNSET).

### 5.4 Privacy and redaction

- **Environment values are never recorded.** The record schema has no
  environment map. The projection drops journal fields named `env`,
  `environment`, `env_*` or `env.*`, and drops the `value` field of a
  `replay-env` record (the one event that carries an env KEY=value pair).
  No output — JSONL, export, OTLP attribute, error message — carries an
  environment value.
- **argv is logged by default** (the redacted projection of §5.2), and
  never duplicated unredacted in `detail`.
- **Redaction policy.** `TEBAKO_AUDIT_REDACT` is a comma-separated list:
  a token starting with `-` (e.g. `--password`) names an argv flag whose
  following argv element becomes `***`, and whose `--flag=value` suffix
  becomes `--flag=***`; any other token names a journal field key whose
  value becomes `***` (the `argv` key replaces the whole argv array with
  a single `***`). The policy applies to the query JSONL view, `--follow`
  and every export format, so the OTLP payload carries the same redacted
  values as the local records.
- **Size caps and rotation (status).** Rotation and retention remain
  operator policy (§8); the tools never rotate the journal, and `--seal`
  before rotation keeps the seam auditable. The structured reader is
  bounded: `--follow` reads only complete new bytes per 100 ms poll and
  restarts from the top when the file shrinks; an export holds O(records
  exported). No automatic journal rotation is implemented by this spec.

### 5.5 The auditor report (`audit_report_schema: 1`, tebako#1397)

`tebako audit report` composes an offline auditor document from the
journal without network. `--format` selects `json` (schema-versioned),
`html`, or `txt` (default); `--json` is the JSON alias; `--since` /
`--until` filter the listed records (the file's `totals` always reports
the whole ledger); `--journal <path>` reads another journal; `--strict`
turns malformed journal lines into exit 80.

The document's keys (schema card `docs/spec/schemas/audit-ledger.yaml`):

| key | meaning |
|---|---|
| `audit_report_schema` | `1` forever; extensions add keys |
| `generated_at` / `generator` | UTC RFC 3339 generation time and `{name, version}` |
| `journal` / `window` | the journal path and the `since`/`until` window (null when unset) |
| `totals` | `lines`, `records`, `malformed`, `selected`, `runs`, `installs`, `upgrades`, `signature_verifications`, `policy_hashes`, `jail_denials` |
| `anchor` | the verification block: `mode` (`anchor-log` / `seal` / `none`), `anchor_log`, `outcome`, `verified`, `finding`, `detail`, `sealed_lines`, `tail`, `head`, `seal_ts`, `signer`, `signature`, `divergence`, `anchor_detail` (the full anchor object when `--anchor <log>` was given) |
| `runs[]` | each `run-receipt` parsed into its fields plus `line`, `ts`, `signer`, `signature` (`valid`/`unknown-key`/`invalid`/`unsigned` verified against the local trusted keyring) |
| `installs[]` | the install-class records in file order (`payload-installed`, `payload-uninstalled`, `runtime-own-install`, `bundle-installed`, `bundle-staged`, `profile-applied`, `origin-rebind`, registry/yank records, …) |
| `upgrades[]` | the upgrade records (`bundle-upgraded`, `self-update`) |
| `signature_verifications[]` | the verify- and trust-class records (§5.2) with their signer/verdict and fields |
| `policy_hashes[]` | distinct effective jail policy specs with their sha256 and observation count |
| `malformed[]` | unparseable journal lines, always present (empty when clean) |
| `problems[]` | damaged run-receipt records (named, never silently skipped) |
| `proved[]` / `not_proved[]` | the explicit proof boundary, rendered in every format |
| `signing` | `{signed, signer, sidecar, arms}` or the loud `unsigned_note` |
| `agent_evidence` | present only with `--agent <id>` (spec 51 §7): the identity's `policy` snapshot, `revoked`/`halted` state, `calls`/`allowed`/`denials`/`bounds_hits`/`allowlist_denials`/`denials_by_reason`, per-`tools[]` counts, `receipts`/`receipts_signed`/`receipts_valid`, `revocations`/`restores`/`halts`/`resumes`, and the `ncsc_checklist[]` (`{id, framework, item, status, evidence}`; statuses `satisfied` / `partial` / `gap` / `not-exercised`) mapped to the UK NCSC agentic-AI guidance and EU AI Act Articles 12 and 14 |

**`--agent <id>`.** Selects the records that name the identity
(`agent=<id>` — its `mcp-call` records, its `run-receipt`s and its
`agent-revoke`/`agent-restore` controls) plus the global
`agent-halt`/`agent-resume` records, and adds the `agent_evidence` block
above. The report stays offline: the policy document and the lock files
are read from `$TEBAKO_HOME/agents/` when present (a missing policy is
reported as `gap`, never invented).

**Anchor verification.** With `--anchor <log>` the report verifies the
journal against the anchored checkpoints exactly like `audit --verify
--anchor` (§4.5) without reading the local seal file; without it the
local seal file is used when present, else the outcome is `unsealed`.
A tampered journal **still produces the report** — `anchor.outcome` is
`tampered`, `anchor.finding` names `altered` / `removed` / an `anchor-*`
finding — and the command then exits 80 (71 for the anchor-signature
class) with the finding named on stderr. Damage is never hidden behind a
zero exit.

**Signing.** With `--key`/`--key-file` (and optionally `--pqc-key` /
`--pqc-key-file`, or the signing key's own composite arm) the report is
written to `--out <file>` signed classical (`<file>.asc`) and PQC
(`<file>.pqc.asc`) through `tebako-pkg::sign`, beside a `<file>.sha256`
sidecar (`<sha256>  <basename>`). Signing without `--out` is a named
usage error; `--pqc-key` without a classical key is refused by name; a
PQC key that cannot be served on this build fails closed (71). Without a
key the report is emitted UNSIGNED, loudly. `tebako audit report verify
<file> [--json]` re-checks the sidecar digest (mismatch → exit 80, named
`tampered`) and every `.asc`/`.pqc.asc` arm against the trusted keyring
(untrusted/invalid → exit 71). `--out` without a sidecar on verify is the
named IO error (74).

**What is proved, and what is not.** The `proved[]` / `not_proved[]`
arrays ride every report. Proved: the listed records match the verified
chain/anchor; signed receipts verify against the trusted keyring; the
listed events are the matching journal records in file order. Not proved:
an unsealed or unsigned journal can be rewritten and re-sealed by a
writer; the journal records tebako-surface decisions, not payload
behaviour outside an interposed/jailed surface; host clock correctness;
compromise of the host or of the signing key; side effects on channels
other than stdout/stderr.

## 6. Named errors and exit codes

| code | name | meaning |
|-----:|------|---------|
| 80 | `EX_TEBAKO_LEDGER` | `--verify` / `verify` found a mismatch or an invalid seal signature; an unparseable seal record; an `altered` / `removed` finding or an `anchor-fork` / `anchor-seq-gap` / `anchor-truncated` / `anchor-rollback` / `anchor-malformed` / `anchor-empty` anchor finding; or `--strict` with malformed journal lines |
| 71 | `EX_TEBAKO_SIGNATURE` | an anchor head's signature does not validate (`anchor-signature-invalid`, the spec 41 §7 class) |
| 74 | `EX_TEBAKO_IO` | the journal, seal or anchor log cannot be read or written; a query on a host with no journal yet; `--verify` with no seal yet or no anchor log; an unwritable `export --out`; an OTLP send transport/HTTP failure |
| 64 | `EX_USAGE` | unparseable filter or time, unknown flag or export format, `--seal` with filters, `--seal` together with `--verify`, `--anchor` on a plain query, `--follow` without `--json`, `--json` together with `--json-doc`, `--send` with no endpoint or with a non-`otlp-json` format; `audit report` signing without `--out` or format/option misuse |

Every message names the file and the remedy — never "invalid input".

## 7. The auditor's walk

The arc's acceptance, spelled out as the steps an auditor with no tebako
knowledge performs. Each step is offline and needs only public artifacts
plus this document:

1. `tebako audit --json > ledger.jsonl` — the host's decisions as
   structured event records (§5.2); `tebako audit --json-doc >
   ledger.json` for the `audit_schema: 1` document.
2. `tebako audit --event fetch,runtime-fetch-verified --json` — every
   byte source and its verification verdict.
3. Take any `sha256` from step 2 and check the artifact against the
   registry row and its attestation (`gh attestation verify`), then
   reproduce the payload image per spec 14's reproducible-press rule.
4. `tebako audit --verify` — the ledger's own integrity, against the
   seal the host wrote; or `tebako audit --seal` first on a host that
   never anchored. With a published anchor log, `tebako audit --verify
   --anchor <log>` checks the ledger against the anchored checkpoints
   without trusting the host's local seal file.
5. Confirm the mount set (`--event composition,overlay,decrypt`) matches
   the package's declared dependency tree (`tebako closure`).
6. Archive `ledger.jsonl` + the seal file (and the anchor log when one
   was published); a later `--verify` (or `--verify --anchor <log>`) on
   the archived set proves the archive is what the host wrote.
   `tebako audit report --format json --anchor <log> --out report.json
   --key <keyid>` (or html/txt) emits the signed auditor report
   (`audit_report_schema: 1`) with its `.sha256` sidecar and
   `.asc`/`.pqc.asc` arms; `tebako audit report verify report.json`
   re-checks it offline.
7. For an incident window, `tebako audit export --since <t> [--until
   <t>] --format jsonl --out window.jsonl`, or `--format otlp-json` to a
   local collector with `--send` / `--otel-endpoint <url>` (opt-in,
   §5.3). Set `TEBAKO_AUDIT_REDACT=--password,--token` on the exporting
   host so sensitive argv values are already `***` when the records leave
   the machine (§5.4).

## 8. What this spec does not own

- The event names and their field vocabularies — the writers own those
  (§2.3 is a census, not a registry).
- Rotation, retention: operator policy. The seal is the seam that makes
  rotation auditable, and that is all this spec says about it (§5.4
  records what the structured reader does around rotation). Remote
  shipping is the opt-in export of §5.3 (local-only by default); the
  anchor log's hosting/publication (a git release asset, a shared volume,
  a CT-style service) remains operator policy — this spec defines only
  the file grammar and the verification, and a rotation starts a fresh
  anchor log.
- The signature mechanism itself: spec 09 owns OpenPGP, the keyring and
  the pinned trust store; this spec only names where a seal's signature
  is checked.
