# 55 — Image deltas: content-defined chunking, delta re-press and signed updates

**Status: PARTIAL (tebako#1445).** Shipped: the one content-defined
chunker (`tpkg::cdc`), the image-delta manifest and carrier
(`IMAGE-DELTA.yaml`, `chunks/sha256/<sha256>`, both signature arms), the
`tebako delta create|apply|verify` verbs, and the incremental press lane
(`tebako press --incremental-from <old-artifact> --delta-out <dir>`).
Recorded, NOT shipped (§7): the machine-wide `~/.tebako/chunks` store,
press-time chunk reuse that skips packing, and the covenant
`update-bytes` cell.

Owner modules: `crates/tpkg/src/cdc.rs` (the chunker — one owner, never a
second boundary rule) and `crates/tebako-cli/src/image_delta.rs` (the
manifest, create/apply/verify). The reused owners are `crate::compliance`
(the one signing lane, the trusted-keyring arm verification),
`crate::bundle` (the shared manifest-arms verifier and layout gate, the
staging helpers) and `tpkg::cdc`. Schema card:
`docs/spec/schemas/image-delta.yaml`. Operator guide:
`docs/delta-repress.md`.

## 1. The property

A payload image (and a pressed package) is a single compressed file. A
re-press of a changed tree rewrites bytes in the middle of that file —
the chunked compression stream and the inlined metadata — and leaves the
rest untouched. A file-level diff would therefore carry the whole
artifact, and every version would ship the whole image again.

The image delta is the answer:

- **Content-defined boundaries** (not a fixed grid) so the chunks the
  new artifact shares with the old one keep their identity even when an
  edit shifts every subsequent byte;
- **content-addressed carrier**: a chunk the target shares with the base
  is named by its **base offset** and never copied; only the chunks the
  target has and the base lacks travel, as blobs under
  `chunks/sha256/<sha256>`;
- **dual-arm signing** of the manifest (spec 09 §5b's declared-arms
  rule), verified against the trusted keyring by the one verifier;
- **fail-closed application**: the base digest, every chunk digest and
  the assembled target digest are checked BEFORE the output path is
  touched, and the write is a temporary sibling renamed into place.

**The boundary with spec 50 (bundle delta) is explicit.** The bundle
delta diffs two verified bundle TREES (file-scoped entries, `DELTA.yaml`);
the image delta diffs two single-file artifacts at CHUNK scope
(`IMAGE-DELTA.yaml`). They share the rules and the code — the arms
verifier, the layout gate, the staging and signing passes, the refusal
classes — and differ only in what a "change" is. Neither replaces the
other: a bundle update still carries changed files whole (a payload's
chunk-level story rides the image delta, spec 50 §2 unchanged).

## 2. Content-defined chunking — `tpkg::cdc`

**Algorithm `gear-cdc-1`** (FastCDC's normalized chunking over a gear
rolling hash), pure Rust, no dependency, no platform input:

- `h = (h << 1).wrapping_add(GEAR[byte])` over `u64`; `GEAR` is a
  256-entry table built at compile time from a fixed splitmix64 stream.
  After 64 shifts no earlier byte is left in `h`, so a cut decision at
  position `i` is a function of the 64-byte window ending at `i` — an
  edit perturbs only the chunks it touches and the stream re-synchronises
  within one maximum chunk.
- Cut rule: positions below `min` never cut; positions in `[min, min +
  avg)` test the harder mask (`(avg × 2) − 1`, one more zero bit);
  positions in `[min + avg, max)` test the easier mask (`(avg / 2) − 1`);
  `max` cuts unconditionally. The trailing chunk may be shorter than
  `min`.
- Parameters (`CdcParams {min, avg, max}`): `min ≥ 64` (the gear window),
  `avg` a power of two with a mask bit count in `[2, 30]`, `min ≤ avg ≤
  max`. Malformed parameters are a named refusal
  (`CdcParamsError`), never a clamp. The image-delta defaults
  (`CdcParams::IMAGE`) are **16 KiB / 64 KiB / 256 KiB**.
- `chunk_ranges(bytes, params)` returns the chunk ranges, which tile the
  input exactly (contiguous, lengths sum to the input length); an empty
  input yields no chunks.
- **Deterministic**: the same bytes and parameters cut the same
  boundaries on every host, every run.
- **Shift-resistant**: an insertion at the start of an input perturbs
  only the chunks around it — the boundary set and the chunk content
  digests of the tail are unchanged (`tpkg::cdc`'s unit suite pins
  both).
- **Parameters travel with the delta**: the manifest records the
  `chunking:` block it was cut with; **applying a delta never
  re-chunks** — it replays the recorded chunk list and verifies digests.
  A later default change cannot orphan an existing delta.
- **Old images carry no chunking metadata** and stay readable: the
  chunker runs in the delta builder, never in the reader or the mount
  path.

## 3. The image delta carrier

```
<delta>/
  IMAGE-DELTA.yaml                     the schema-1 manifest (below)
  chunks/sha256/<sha256>               one blob per ADDED chunk
  signatures/IMAGE-DELTA.yaml.asc      classical detached arm
  signatures/IMAGE-DELTA.yaml.pqc.asc  PQC (composite) detached arm
```

The delta root may hold only these files — an unexpected file or a
symlink fails closed (the shared layout gate, `bundle::verify_manifest_layout`).

**`IMAGE-DELTA.yaml` (image_delta_schema 1; additive-only).**

| key | meaning |
|---|---|
| `image_delta_schema` | integer `1`; any other value is a named refusal (65) |
| `generated_at` | RFC 3339 UTC (`reproducible_stamp` — pins to `SOURCE_DATE_EPOCH` when set) |
| `generator` | `{name: tebako, version}` |
| `chunking` | `{algorithm: gear-cdc-1, min, avg, max}` — `tpkg::cdc`'s parameters |
| `base` | `{image_sha256, size}` — the artifact the delta applies to |
| `target` | `{image_sha256, size}` — the artifact it reconstructs |
| `chunks` | the target recipe, in order (rows below) |
| `reused_chunks` / `reused_bytes` | the chunks named by base offsets (never carried) |
| `added_chunks` / `added_bytes` | the chunks carried as blobs |
| `signed` | `true` (a delta is always signed) |
| `signer` | `{keyid, pqc_keyid}` — both arms are mandatory |
| `signatures` | `{arms: [{path, arm: classical\|pqc, keyid, covers: IMAGE-DELTA.yaml}]}` |

**`chunks[]` rows.** Every row is `{op, length, sha256}` plus:

- `op: reuse` — `base_offset` (the offset of the identical chunk in the
  base artifact); **no blob**. A base chunk is indexed by
  `sha256(chunk)`; the **first** occurrence in base order wins, so the
  emitted offsets are deterministic.
- `op: add` — `blob` = `chunks/sha256/<sha256>` (the content address).
  The blob is written once even if the same content appears twice.

The row list **is** the target: concatenating the rows' bytes yields the
target artifact. The manifest's counts must agree with its rows and the
rows must sum to `target.size` — an inconsistent manifest is an integrity
refusal (70).

## 4. Signing, verification and application

**Signing — both arms, mandatory.** The manifest is signed through the
one signing lane (`tebako-pkg::sign`, `--no-sums`) with BOTH arms
(spec 09 §5b): classical `.asc` and PQC `.pqc.asc` over the exact
`IMAGE-DELTA.yaml` bytes. The key must be dual-mode (carry the composite
PQC subkey) or `--pqc-key` / `--pqc-key-file` must name the PQC key: a
classical-only key is refused by name (71) and leaves no output
directory; no key at all is a usage refusal (65). The manifest records
its own arms (a second signing pass after the arm list is written — the
spec 50 §2 pattern).

**Verification** (`bundle::verify_manifest_arms`, the shared verifier):
`signed: true`, a classical AND a PQC arm over `IMAGE-DELTA.yaml`, each
arm's declared keyid equal to the recorded signer, each arm file present
and cryptographically verified against the trusted keyring
(`tebako_signer::verification_keyring`). Missing/invalid arm or an
untrusted signer is a named refusal (71).

**Apply — every check precedes the first write**, in this order:

1. **Manifest parse** — `IMAGE-DELTA.yaml` parses and carries
   `image_delta_schema: 1` (65).
2. **Signatures** — both arms verified against the trusted keyring
   (71). The arms are checked BEFORE the manifest's own rules are
   interpreted: a tampered manifest fails as a bad signature, never as a
   coincidentally-invalid row.
3. **Manifest rules** — `chunking.algorithm` is `gear-cdc-1` with valid
   parameters, row ops in `reuse`/`add`, digests well-formed, blob paths
   content-addressed, counts and lengths consistent (65 / 70).
4. **Layout** — no unexpected file, no symlink (65).
5. **Chunks** — every added chunk blob exists, hashes to its pinned
   digest and matches its pinned length; every reuse range lies inside
   the pinned base (70).
6. **Base digest** — the base artifact's sha256 and length equal
   `base.image_sha256` / `base.size`. A different base is the named
   **base digest mismatch** refusal (70), naming the base shown, its
   digest and the expected digest — a delta is never applied to the
   wrong base.
7. **Assemble** — each row's bytes are appended, re-verifying every
   chunk digest on the way (a reuse slice is hashed against its pinned
   digest).
8. **Target digest** — the assembled artifact's sha256 and length equal
   `target.sha256` / `target.size` (70), else the reconstruction is
   refused and nothing is written.
9. **Atomic write** — the bytes go to a temporary sibling of the output
   and are renamed into place: a refused delta leaves any existing file
   at the output path byte-identical, and a failed write leaves no
   partial artifact.

**Refusal classes.** 65 usage (malformed manifest, schema, algorithm,
occupied output, no key) · 70 integrity (wrong base, tampered or
incomplete chunk, inconsistent manifest, target digest mismatch) · 71
signature (missing/unknown arm, invalid signature, untrusted signer,
classical-only key).

## 5. The verbs

```
tebako delta create <old-artifact> <new-artifact> --output <dir> \
       [--key <keyid> | --key-file <path>] \
       [--pqc-key <keyid> | --pqc-key-file <path>] [--json]
tebako delta verify <delta-dir> [--json]
tebako delta apply <old-artifact> <delta-dir> --output <new-artifact> [--json]
```

- `create` refuses an occupied output path (65 — a delta never
  overwrites) and creates the directory from a staging dir beside it
  (tmp + rename).
- `verify` is offline and needs no base artifact: schema, both arms,
  layout, every added chunk digest, the counts. Its report pins the base
  digest the delta expects.
- `apply` is the §4 order; the output replaces any existing file
  atomically.
- `--json` prints one `schema_version: 1` document: `create` → `output`,
  `base`/`target` (`image_sha256`, `size`), `reused_chunks`,
  `added_chunks`, `reused_bytes`, `added_bytes`, `delta_bytes`,
  `transfer_ratio`, `keyid`, `pqc_keyid`; `verify` → the same with
  `delta` in place of `output`; `apply` → `output`, `sha256`, `size`,
  `chunks`, `reused_chunks`, `added_chunks`, `reused_bytes`,
  `added_bytes`.

**The incremental press lane (spec 20 §6's press, extended).**

```
tebako press ... --incremental-from <old-artifact> [--delta-out <dir>] \
       [--key <keyid> | --key-file <path>] \
       [--pqc-key <keyid> | --pqc-key-file <path>]
```

After the package is stitched, the press emits the signed image delta
from `<old-artifact>` (the previous pressed package or image) to the
package it just wrote, at `--delta-out` or `<package>.delta`, and prints
the transfer line. The flag grammar is refused by name before any press
work — the CLI's option-grammar class (exit 1, the `--accept` /
`--emit-recipe` refusals' class): `--delta-out` without
`--incremental-from`; `--key`/`--pqc-key` without `--incremental-from`;
`--incremental-from` without a classical key (the delta must carry both
arms); `--incremental-from` with `--suite` (a suite press builds one
package per entry).

**Honest boundary.** The press itself still builds the full image: the
LimniFS writer (`limnifs-write`, spec 20 §6) owns the packing and offers
no chunk-reuse input. What this lane ships is the **transfer**: the
update an operator or an updater downloads is the delta, not the image.
Press-time packing reuse is recorded in §7.

## 6. Acceptance (executed in `crates/tebako-cli/tests/image_delta.rs`)

The fixture presses two real LimniFS images with `image::build_image`
(the press path, spec 20 §6) from two trees that differ by one edited
file and one added file (~2.3 MiB payload), then:

- **chunking**: deterministic, exact tiling, bounds respected, an
  insertion at the start perturbs only the chunks around it, an in-place
  edit changes at most the chunks covering it (`tpkg::cdc` unit suite);
- **round trip**: `apply` reconstructs the new image **byte-identically**
  (and re-applies over an existing output atomically);
- **refusals**: wrong base → 70 naming `base digest mismatch` and the
  digest shown; tampered chunk blob → 70 naming the tamper; tampered
  manifest → 71; dropped PQC arm → 71; untrusted signer → 71; output path
  untouched in every case;
- **the share**: the delta directory's bytes over the new image's bytes
  is measured and asserted ≤ 20 % for the small update. Measured on the
  fixture: old image 3 149 795 B, new image 3 282 005 B, delta 180 631 B
  = **5.50 %** (2 added chunks / 169 858 B, 36 reused chunks /
  3 112 147 B) — the test prints the numbers it measured;
- **old images**: no image carries chunking metadata and every existing
  image stays readable — the chunker runs only in the delta builder.

## 7. Roadmap hooks (recorded, NOT committed)

- **`~/.tebako/chunks` machine-wide chunk store.** Chunks are carried
  inside the delta today; a content-addressed store under
  `$TEBAKO_HOME/chunks` would let a chunk another artifact already
  delivered be referenced instead of shipped, and would give GC a home.
  Recorded.
- **Press-time chunk reuse that skips packing.** "Re-press ≤ 2 s" needs
  the writer to accept the previous image's chunk index and reuse drops
  it can prove identical — a `limnifs-write` API (spec 20 §7's
  content-addressed dedup hook). The product half is ready: the chunker
  and the manifest are format-neutral and already run over the writer's
  output bytes. Recorded.
- **The covenant `update-bytes` cell.** The transfer share is measured in
  the spec-55 test fixture; a benchmark/covenant axis (spec 27 §11)
  produced by `tebako-bench` from a re-press leg is not authored here.
  Recorded.
- **Registry / install / updater wiring.** A registry row may later name
  a delta against the previous version and `tebako install` / the
  desktop updater may apply it over `$TEBAKO_HOME` (the spec 50 §3
  upgrade engine's staging + snapshot discipline is the pattern).
  Recorded.
