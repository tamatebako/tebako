# The audit ledger — what ran here, and how to prove it

Every tebako process leaves a record. The loader writes what it fetched
and verified; the driver writes what it mounted and what the jail refused;
the shim writes what it dispatched. All of it lands in one file:

```
~/.tebako/journal.log        ($TEBAKO_JAIL_JOURNAL overrides the path)
```

`tebako audit` reads it — and can anchor it so nobody can quietly change
it later. This page is how to use both halves.

## Reading the ledger

No filters means the whole file, verbatim, in file order:

```console
$ tebako audit
1761000000 event=fetch origin=https://…/mn.tfs sha256=abc123
1761000001 event=runtime-fetch-verified sha256=abc123 verdict=ok
1761000002 event=composition mount=/app slot=0
1761000004 event=payload-installed name=metanorma version=1.17.0
4 of 4 record(s) in /home/u/.tebako/journal.log
```

The records on stdout are the file's own bytes, so you can pipe them
somewhere without losing anything; the `N of M` line goes to stderr.

Filters compose. This is the useful one when you are auditing a download:

```console
$ tebako audit --event fetch,runtime-fetch-verified,payload-signature-trusted --since 2026-10-20T00:00:00Z
```

| flag | what it keeps |
|------|---------------|
| `--since <t>` / `--until <t>` | unix seconds or `YYYY-MM-DDTHH:MM:SSZ` (UTC). Local time is never guessed |
| `--event <a,b,c>` | exactly these event names; repeatable |
| `--artifact <needle>` | records whose body contains the needle — a payload name, a version, a sha256, a URL fragment |
| `--tail <n>` | the last `n` matches, in file order |

`--count` prints just the number. `--json` projects every matching
record into the schema-versioned structured event record (one JSON object
per line, JSONL) on stdout alone — timestamp, event class, actor/parent,
tool and runtime identity + digest, argv, policy, mounts, exit and
duration, signature state, and the remaining journal fields under
`detail`:

```console
$ tebako audit --event jail-deny --json | jq -r '.event, .detail.path'
denial
/etc/shadow
```

`--json --follow` tails the journal and streams each new record until you
interrupt it (100 ms poll, complete lines only). `--json-doc` gives the
`audit_schema: 1` document (`jq '.matched, .records[0].fields.path'`), and
`--journal <path>` points any audit verb at a specific journal file.

### Export, OpenTelemetry, and redaction

`tebako audit export --since <t> [--until <t>] [--format jsonl|otlp-json]
[--out <file>]` exports the structured records, either as JSONL or as an
OpenTelemetry OTLP/HTTP JSON traces payload (one span per record, resource
`service.name=tebako`, attributes `tebako.<field>`). Export is local-only;
a POST to a collector happens only when you opt in with `--send` (endpoint
from `TEBAKO_OTEL_ENDPOINT`) or `--otel-endpoint <url>`. A failed send is
a named error (exit 74) and the local export is already written/printed;
the journal is never touched.

Environment values are never recorded. argv is logged by default; set a
redaction policy to mask sensitive flags or fields in every output:

```console
$ TEBAKO_AUDIT_REDACT=--password,--token tebako audit --json
```

Each named argv flag's following value (and `--flag=value` suffix) becomes
`***`; any non-flag token names a journal field whose value becomes `***`.

`tebako audit verify [--journal <path>]` (or `--verify`) checks the hash
chain and anchor and prints an `OK:` summary on success; tamper or an
anchor gap is a named finding with exit 80 (71 for a forged anchor head).

`--strict` turns damage into a failure (exit 80). Without it, damage is
reported but a query still succeeds — an operator diagnosing a host should
see everything, including the lines nothing could parse.

**A query writes nothing.** It does not stamp the store layout, install
network config, or append to the journal. You can run it on a host whose
`~/.tebako` was written by an older tebako.

## Anchoring it

An append-only file with no anchor proves nothing: anyone can delete a
run's records and the file still looks like a ledger. The anchor is a
chained digest stored beside the journal:

```console
$ tebako audit --seal
sealed 812 record(s) of /home/u/.tebako/journal.log at 1761000123 — head 1f0c… (signer abcdef0123456789)
$ tebako audit --verify
/home/u/.tebako/journal.log: sealed
  the chain matches the signed seal of 1761000123 over 812 record(s) (signer abcdef0123456789)
  seal 1761000123 covers 812 record(s); the journal holds 815 now; 3 unsealed
  signature: valid
```

- Each seal covers the whole file as it stands. Later records are the
  "unsealed tail" and are reported as such — never hidden.
- The chain is `h_i = SHA-256(h_{i-1} ‖ line_i)` over exact bytes, so any
  edit, deletion or insertion shifts every later digest.
- The seal is signed with this machine's press-local key, and that key is
  registered in the store's own keyring first: the machine verifies what
  it wrote. `TEBAKO_SIGN=0` gives you an UNSIGNED seal — still useful,
  and it says out loud that it detects edits, not forgery.

If something changed, `--verify` names the interval instead of shrugging:

```console
$ tebako audit --verify
/home/u/.tebako/journal.log: tampered
  records 411–812 were altered: the seal of 1761000123 covers 812 record(s) and no longer matches (no earlier seal narrows it further)
  seal 1761000123 covers 812 record(s); the journal holds 812 now; 0 unsealed
  signature: valid
Tebako script failed: … [80]
```

Two more cases worth knowing: a seal covering more lines than the file
holds reports records **GONE**; and a valid chain under a seal whose
signature does not validate reports a tamper — a re-seal is exactly what
forgery looks like, so a matching chain never overrides a bad signature.

## Anchoring it in a transparency log

A seal beside the journal detects edits, but whoever can write the
journal can rewrite it and seal it again. For evidence someone else can
check, append the checkpoint (the chain head, line count and timestamp)
to an opt-in, append-only **anchor log** — any file path, no service:

```console
$ tebako audit --seal --anchor /srv/audit/anchor.log
sealed 812 record(s) of /home/u/.tebako/journal.log at 1761000123 — head 1f0c… (signer abcdef0123456789)
anchored checkpoint seq 0 in /srv/audit/anchor.log — root 9a3e… prev - (signer abcdef0123456789)
```

Each anchor log line is a spec-41-shaped head record carrying the
checkpoint's RFC 6962 tree root over the journal lines and the spec 40
chain head, chained by `seq`/`prev` and signed with the same key as the
seal (an unsigned anchor says so on stderr).

An auditor verifies the journal against the anchor log **without**
needing or trusting the operator's local `journal.log.seal`:

```console
$ tebako audit --verify --anchor /srv/audit/anchor.log
/home/u/.tebako/journal.log: sealed
  the journal matches anchored checkpoint 0 of 1761000123 over 812 record(s) (chain head and RFC 6962 root agree; signature valid)
  seal 1761000123 covers 812 record(s); the journal holds 812 now; 0 unsealed
  signature: valid
  anchor /srv/audit/anchor.log: 1 checkpoint(s), newest seq 0 — finding: none
```

If a covered segment changed, the check fails with a **named finding**:

- `altered` — a covered line was edited, or an insertion shifted the
  segment; the report names the divergence interval.
- `removed` — the anchored checkpoint covers more lines than the journal
  holds (records were deleted).
- `anchor-fork`, `anchor-seq-gap`, `anchor-truncated`, `anchor-rollback`,
  `anchor-malformed`, `anchor-empty` — the anchor log itself is damaged
  or forked (exit 80).
- `anchor-signature-invalid` — an anchor head's signature does not
  validate (exit 71, the spec-41 signature class).

```console
$ tebako audit --verify --anchor /srv/audit/anchor.log --json
{"audit_schema":1,"journal":…,"verify":{"outcome":"tampered",…,"finding":"altered",…,
 "anchor":{"anchor_schema":1,"log":"/srv/audit/anchor.log","checkpoints":1,"seq":0,…,
             "sound":true,"finding":"altered",…}}}
```

The journal's own line grammar never changes: checkpoints live only in
the seal and the anchor log.

## The auditor's walk

Someone with no tebako knowledge, offline, with only public artifacts:

1. `tebako audit --json > ledger.jsonl` — the host's decisions as
   structured records (`--json-doc > ledger.json` for the
   `audit_schema: 1` document).
2. `tebako audit --event fetch,runtime-fetch-verified` — every byte source
   and its verdict.
3. Check a `sha256` from step 2 against the registry row and its
   attestation (`gh attestation verify`), then reproduce the payload image
   from its recipe (see the reproducible-press rule in the spec set).
4. `tebako audit --verify` — the ledger's own integrity; with a published
   anchor log, `tebako audit --verify --anchor <log>` checks it against
   the anchored checkpoints without trusting the local seal file.
5. `tebako audit --event composition,overlay,decrypt` against the
   package's declared dependency tree (`tebako closure`).
6. Archive `ledger.json`, `journal.log.seal` and the anchor log; a later
   `--verify` (or `--verify --anchor <log>`) on the archived set proves
   the archive is what the host wrote.

## The events you will actually filter on

| question | events |
|---|---|
| fetch and verify | `fetch`, `delta-fetch`, `runtime-fetch-verified`, `runtime-index-verified`, `unsigned-runtime-fetch`, `payload-signature-trusted` |
| install and bind | `payload-installed`, `payload-uninstalled`, `origin-rebind`, `registry-key-pinned` |
| mount and compose | `composition`, `overlay`, `decrypt`, `lazy-seed` |
| resolve and exec | `runtime-source-registry`, `runtime-edge-resolved`, `executable-edge-resolved`, `spawn-shim-note` |
| policy | `jail-deny`, `jail-allow`, `vfs-deny`, `vfs-write`, `lib-load` |

The list is a census, not a whitelist: an event a future tebako writes is a
first-class record here, filterable by name, and it never breaks a reader.

## Reference

- `tebako audit [--since] [--until] [--event] [--artifact] [--tail] [--journal] [--count] [--json [--follow] | --json-doc] [--strict]`
- `tebako audit export [filters] [--journal] [--format jsonl|otlp-json] [--out <file>] [--send] [--otel-endpoint <url>] [--strict]`
- `tebako audit --seal [--json] [--anchor <log>]`
- `tebako audit --verify [--json] [--strict] [--anchor <log>]`
- `tebako audit verify [--journal] [--json] [--strict] [--anchor <log>]`
- Exit codes: 0 sealed, 80 ledger finding (tamper, bad seal signature,
  an anchor integrity finding, `--strict` with damage), 71 a forged
  anchor head signature, 74 unreadable file / no seal yet / no anchor
  log, 64 usage.
- Normative contract: `docs/spec/40-audit-ledger.md`,
  `docs/spec/schemas/audit-ledger.yaml`, and
  `docs/spec/schemas/audit-event.yaml`.
