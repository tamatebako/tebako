# Delta re-press: shipping updates as image deltas

This page is the operator's guide to content-defined chunking and signed
image deltas — how to ship a payload update by transferring only the bytes
that changed. Normative details live in spec 55 (`docs/spec/55-image-delta-repress.md`);
the schema card is `docs/spec/schemas/image-delta.yaml`.

## What it is for

A payload image (or a pressed package) is one compressed file. A re-press
of a changed tree rewrites bytes in its middle and leaves the rest alone,
so every version used to ship the whole artifact again. The image delta
cuts both artifacts at **content-defined boundaries** (`tpkg::cdc`, a
FastCDC-style gear hash), names every chunk the new artifact shares with
the old one by its **offset in the old file**, and carries only the
chunks that are new — under content addresses, signed with both signature
arms (classical + PQC), and verified before anything is written.

The rules in one line: chunks the two artifacts share travel as offsets,
never as bytes; a wrong base, a tampered delta or a bad signature is a
named refusal and leaves the target untouched.

## Three commands

```sh
# 1. Create a delta from the old artifact to the new one (dual-mode key).
tebako delta create app-2.0.tfs app-2.1.tfs --output app-2.1.delta \
    --key <keyid>            # or --key-file <path>; --pqc-key/--pqc-key-file

# 2. Verify it offline against the trusted keyring (no base needed).
tebako delta verify app-2.1.delta

# 3. Reconstruct the new artifact from the old one and the delta.
tebako delta apply app-2.0.tfs app-2.1.delta --output app-2.1.tfs
```

Every verb takes `--json` and prints one `schema_version: 1` document
(`create`: the endpoints, the chunk counts, `delta_bytes`,
`transfer_ratio`, the signer keyids; `verify`: the same for the delta's
own report; `apply`: the output path, `sha256`, `size`, the counts).

`app-2.1.tfs` is **byte-identical** with the new artifact. `create`
refuses an occupied output directory; `apply` writes the bytes to a
temporary sibling and renames them into place, so a refusal leaves any
existing file at the output path byte-identical.

## What the delta directory holds

```text
app-2.1.delta/
  IMAGE-DELTA.yaml                     the manifest (schema 1)
  chunks/sha256/<sha256>               one blob per ADDED chunk
  signatures/IMAGE-DELTA.yaml.asc      classical arm
  signatures/IMAGE-DELTA.yaml.pqc.asc  PQC arm
```

`IMAGE-DELTA.yaml` pins `base` and `target` by sha256 and size, records
the chunker's parameters (`chunking: {algorithm: gear-cdc-1, min, avg,
max}`), and lists the target recipe `chunks[]`: `op: reuse` rows name a
`base_offset` (the bytes already in the old artifact) and `op: add` rows
name a blob at `chunks/sha256/<sha256>`. Anything else in the directory —
an extra file, a symlink — is refused.

## The incremental press

`tebako press` can emit the delta as the press finishes:

```sh
tebako press -r . -e app.rb -o app-2.1 \
    --incremental-from app-2.0 \
    --delta-out app-2.1.delta \
    --key <keyid>
```

The press builds the image exactly as it always does (the LimniFS writer
owns the packing) and then writes the signed delta from the artifact named
by `--incremental-from` to the package it stitched, and prints one line:

```
-- delta app-2.1.delta (2 of 38 added chunks, 180 631 of 3 282 005 bytes transferred — 5.5 % of the target)
```

(That line is the measured fixture in `crates/tebako-cli/tests/image_delta.rs`:
a ~6 MiB payload tree with one file edited and one file added.)

`--delta-out` defaults to `<package>.delta`. The flag grammar is checked
before any press work:

| invocation | refusal |
|---|---|
| `--delta-out` without `--incremental-from` | named refusal, exit 1 (the CLI option-grammar class): there is no base to diff |
| `--key`/`--pqc-key` without `--incremental-from` | named refusal, exit 1: the keys sign the delta |
| `--incremental-from` without a classical key | named refusal, exit 1: the delta must carry both arms |
| `--incremental-from` with `--suite` | named refusal, exit 1: a suite press builds one package per entry |

Transport is yours: the delta directory (or its `.tar.gz`) is what an
update channel ships. The previous artifact must be the exact file the
delta was built for — the base digest is checked, and an old artifact
that differs is refused by name.

## Refusals

| exit | class | examples |
|---|---|---|
| 65 | usage | malformed manifest, unknown `image_delta_schema`, unknown `chunking.algorithm`, unknown row `op`, blob not at `chunks/sha256/<sha256>`, occupied `--output`, no signing key, unexpected file in the delta |
| 70 | integrity | **base digest mismatch** (the artifact is not the one the delta was built for), a chunk blob that does not hash to its pinned digest (tampered or incomplete delta), a reuse range outside the base, inconsistent counts/lengths, target digest mismatch after assembly |
| 71 | signature | missing classical or PQC arm, an arm whose keyid is not the recorded signer, an invalid signature over `IMAGE-DELTA.yaml`, an untrusted signer (`tebako keys import`), a classical-only key at `create` |

A refusal writes nothing: the output path is not created (or, if a file
already sits there, it is left byte-identical).

## Signature arms

The delta is signed under **both** arms by rule (spec 09 §5b): a classical
`.asc` and a composite PQC `.pqc.asc` over the exact `IMAGE-DELTA.yaml`
bytes, through the one signing lane. Use a dual-mode key (`--key`), or
supply the PQC key separately (`--pqc-key` / `--pqc-key-file`). A
classical-only key cannot emit a delta (71); no key at all is a usage
refusal (65).

Verification runs against `$TEBAKO_HOME`'s trusted keyring
(`keyring/trusted.pgp`, the trust pins and the embedded roots) — signing
registers the public key in that store, so the same store that created a
delta verifies it. A store that trusts a different key refuses the delta
by name (71) and names the untrusted keyid.

## What is not shipped

- **No `~/.tebako/chunks` store yet.** Chunks are carried inside the
  delta; a machine-wide content-addressed store is recorded in spec 55 §7.
- **The press still packs the full image.** Reusing chunks at pack time
  (the ≤ 2 s re-press target) needs a `limnifs-write` API; the delta lane
  already cuts the writer's output, so the manifest and chunker will not
  change when that lands.
- **No registry/install wiring.** `tebako install` and the desktop
  updater do not consume image deltas yet.
