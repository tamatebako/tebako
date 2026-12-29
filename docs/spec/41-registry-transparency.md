# 41 — Registry transparency: completeness proofs for the public fabric

**Status: SHIPPED** (the RFC 6962 tree, the canonical rows, and §5's
three verbs — `registry snapshot`, `registry log verify`, `registry log
prove` — are in tebako-cli; tebako#887, 17 tests). Amended 2026-11-27
(tebako#1103 — +5 unit tests and 3 golden transcript fixtures, 25
tests): §4's checkpoint gains the countersignature slot — a second key
held under a SEPARATE org's custody witnesses each head (the sigstore
witness pattern: unilateral trust becomes witnessed trust); §5's
verification checks BOTH signatures and names a single-signature
checkpoint as such, never silently downgraded. Amended 2026-12-21
(tebako#1293, tebako#1294 — from @joeartsea's review of tebako#1272):
§1 and §4 name the chain law as the append-only growth proof and state
that the snapshot tree is a row-set commitment whose sorted leaves make
mid-list insertion legal, so RFC 6962 consistency proofs do not apply
between snapshot roots; §4 gains the witness-memory rule (the witness
persists the last countersigned head per registry and refuses any
non-successor, stale head or split view); §5 gains the
`registry log countersign` verb. Amended 2026-12-21 (tebako#1295 —
plural invited witnesses): new §8 normative — the append-only head-record
tree (RFC 6962 consistency proofs now exist), the C2SP signed-note
`tlog-checkpoint` publication, timestamped Ed25519 checkpoint
cosignatures, per-origin witness memory and the `keygen` / `note` /
`verify-note` / `cosign-note` / `consistency-proof` / `trust-note` verbs;
the former §8 becomes §9. Amended 2026-12-29 (tebako#1382 — ML-DSA-44):
§8.3 implements the C2SP-recommended ML-DSA-44 checkpoint cosignature
(C2SP signature type 0x06, FIPS 204 over the `CosignedSubtree` message,
1312-byte public key / 2428-byte timestamp-prefixed value, extension
lines not covered), serving both a log authenticating itself (cosigner
name = the origin) and an invited cosigner; `keygen` gains
`--algorithm ed25519|ml-dsa-44` (Ed25519 default); §8.4's vkey grammar
accepts type 0x06; §8.6's key file gains `algorithm:`; type 0x05 is RFC
6962 `TreeHeadSignature` (static-ct-api), not a note signature, and is
not implemented. Amended 2026-12-25 (tebako#1272,
tebako#1295 — verification hardening and the public-log evidence
runbook): §4 requires the first head at `seq` 0 (a leading gap is a
finding); §8.1 requires the defined empty-tree root when verifying from
size 0; new §8.7 records the publication and evidence runbook for a
publicly witnessed checkpoint (the owner-side external-witness step).

## 1. The property nobody has

A signature over a registry proves that whoever holds the key wrote
*those bytes*. It says nothing about what was there last month. Yanking a
row and re-signing is indistinguishable from the row never existing, and
that is the one attack a mirror cannot detect: every mirror is happy to
serve the smaller file.

Completeness is the missing property, and it needs machinery rather than
good intentions:

- **append-only**: the registry's history is a log that only grows, proved
  by the chain law of §4 (contiguous `seq`, the `prev` link, a signature
  over each head, and a non-decreasing `rows` count) — not by an RFC 6962
  consistency proof over snapshot roots;
- **provable**: one row's presence is provable without shipping the log;
- **auditable**: a row that disappeared without saying so is a NAMED
  alarm, not a diff somebody has to notice.

The machinery is an RFC 6962-shaped Merkle log (Certificate Transparency's
shape) because it is the one construction third-party tooling already
implements: inclusion proofs of `log2(n)` hashes, and a chain of heads
that proves the log only grew.

**Two jobs, two constructions.** The snapshot tree commits to the row SET
at one head: its leaves are the canonical rows sorted by §2's order, so
the tree supports inclusion proofs and root recomputation, and it is NOT
append-only — a new row can insert in the middle of the leaf list, and the
leaves of head *n* are not a prefix of the leaves of head *n + 1*.
RFC 6962 consistency proofs (which assume an append-only leaf order)
therefore do not apply between two snapshot roots (tebako#1293). What
proves that the registry only grew is the chain law of §4: heads are
appended in `seq` order, each names the previous head's `root` in `prev`,
each carries the head key's signature, and `rows` never decreases. A
verifier walking the log verifies the whole chain and thereby that every
head is the successor of the last. The plural-witness layer of §8
adds the append-only construction that does carry RFC 6962 consistency
proofs: a second tree over the head-record payloads in `seq` order
(tebako#1295).

## 2. The canonical snapshot

`tebako registry snapshot <alias|path>` renders every row of a registry
document as ONE canonical line. Determinism is the premise — a snapshot
that shifts when nothing changed is worthless as evidence:

```
<kind> <name>@<version> <platform> <sha256|-> <state> <keyid|->
```

| field | rule |
|---|---|
| `kind` | the document's `kind:` value, verbatim |
| `name@version` | verbatim from the document (one line per row, so a version entry with N platform legs is N lines) |
| `platform` | the triplet, or `universal`; a variant arm renders `<variant-id>:<universal|triplet>` — the arm id never stands alone, so a universal arm can never be mistaken for a triplet |
| `sha256` | the row's anchor digest, lowercase hex; `-` when the row declares none (a runtime index row) |
| `state` | `active`, `withdrawn`, `quarantined`, or `yanked` — spec 04's `status:` value verbatim (`active` when absent), never a second spelling (§6) |
| `keyid` | the row's declared signer keyid when present, else `-` |

**Order**: `(kind, name, version, platform)` — byte order, never document
order. **No** timestamps, host names, comments or map iteration order
enter a line: an author may reorder the YAML, rewrite its comments, or
re-indent it, and the snapshot does not move. Two authors producing the
same set of rows produce the same snapshot.

### 2.1 Where each column comes from (SSOT, never a re-derivation)

- **`platform`** — a `variants:` arm renders its id from
  `tebako_resolve::registry::variant_id()` (spec 28 §2's one derivation).
  A second implementation of that derivation would produce snapshots that
  disagree with resolution, which is the one thing a transparency log
  cannot survive.
- **`sha256`** — the platform row's own `sha256`. A `platforms: universal`
  row carries NO digest column in the registry model (`ReleaseRef` holds a
  reference, not a hash; the anchor is the release's per-asset `.sha256`
  sidecars plus its attestation). Such a row renders `-`, and that is the
  honest value: this log proves the ROW SET is complete, while the
  release's own sidecars and attestations prove the BYTES. A `?sha256=` pin inside the ref, when
  present, is rendered as that pin.
- **`state`** — spec 04's `status:` verbatim (`withdrawn`, `quarantined`
  or `yanked`), `active` when absent. Never a second vocabulary (§6).
- **`keyid`** — the row's declared signer (`signature.keyid`) when present,
  else `-`.

`--json` emits the `registry_log_schema: 1` document:

```json
{"registry_log_schema": 1, "registry": "official", "rows": 412,
 "lines": ["…"], "root": "…", "head_hash": "…"}
```

## 3. The tree

Leaves and nodes are domain-separated, so a leaf hash can never be
mistaken for an interior node:

```
leaf(line_i)  = SHA-256(0x00 ‖ line_i bytes)
node(l, r)    = SHA-256(0x01 ‖ l ‖ r)
empty         = SHA-256("")                    (a registry with no rows)
```

The fold is RFC 6962's: the largest power of two strictly smaller than
the leaf count splits the tree, recursively. An odd tail is carried up,
never padded — padding is what breaks third-party verifiers.

**Inclusion proof** for leaf `i` of `n`: the sibling hashes bottom-up,
serialized as a JSON array of lowercase hex, plus the leaf's index and the
tree's leaf count. A verifier recomputes the root from the line and the
proof; nothing else is needed.

## 4. The log head and the chain law

Each snapshot is appended to the registry's log as one head record
(amended 2026-11-27, tebako#1103 — the countersignature slot):

```
<seq> ts=<unix> root=<hex> rows=<n> prev=<hex|-> key=<keyid> sig=<hex|-> wkey=<keyid|-> wsig=<hex|->
```

- `seq` — 0, 1, 2, … ; strictly increasing, no gaps (a gap is a named
  error: the log was edited). The first head is `seq 0`; a log that
  starts at a later `seq` is a leading gap and a ledger finding (exit 80).
- `prev` — the previous head's `root` (`-` for `seq 0`). A head whose
  `prev` does not match the previous head's `root` is a **fork**, named as
  such: the log diverged and nothing after that point can be trusted.
- `rows` — the snapshot's leaf count; monotonic non-decreasing. A
  tombstone (§6) keeps the row in the snapshot as `withdrawn`, so it
  moves the root but never the count; a decrease is therefore a row
  missing without a tombstone — the mass-yank alarm, a ledger finding
  (exit 80).
- `sig` — detached OpenPGP over

  ```
  tebako-registry-log-1\n<seq>\n<ts>\n<root>\n<rows>\n<prev>\n
  ```

  signed by the registry's declared head key (spec 09 §9.1's `signing:`
  block — the key the registry already carries; no new key class). The
  signature is verified against the pinned trust store, and an unknown
  signer is `unknown-key` (reported, never upgraded to trusted).
- `wkey` / `wsig` — the **countersignature slot** (tebako#1103): `wsig` is
  a detached OpenPGP signature over the SAME canonical payload, issued by
  the **witness key** — a second key held under a SEPARATE org's custody
  (tamatebako holds the head key, tebako-packages holds the witness; the
  custody runbook is `docs/registry-witness-custody.md`). One payload, two
  signatures: a checkpoint that survives one compromised or coerced signer
  is the whole point. The slot is `-`/`-` when the head is unwitnessed.
  Both fields come as a pair or not at all — a torn slot (one present,
  one `-`) is a named finding, because a stripped countersignature must
  never read as a quiet single-signature checkpoint.
  The signed payload does NOT change and the payload tag stays
  `tebako-registry-log-1`: the slot rides as two trailing named tokens, so
  a pre-amendment reader parses a witnessed head and simply never looks at
  them (v1 readers never break on v2 packages — spec 00 invariant 7), and
  a post-amendment reader defaults a pre-witness log's slot to `-`. One
  slot, one witness: the head log's one-slot rule is unchanged; plural
  invited witnesses sign a separate checkpoint artifact instead (§8), so
  this slot's grammar never grew a second pair.

**The witness remembers (tebako#1294).** A countersignature is evidence
that the witness saw a head in its place in the chain only if the witness
can refuse to sign a different head at the same position. The witness
therefore persists, per registry, the last head it countersigned — its
`seq` and `root` (and its own `wkey`) — and accepts only a direct
successor or a catch-up run of direct successors: each next head has
`seq = last_seq + 1` and `prev` equal to the remembered `root` (the head
at the remembered `seq`, when present in the log, must also carry the
remembered `root`). The witness REFUSES, with a named ledger finding
(exit 80):

- **split view** — the log carries a different `root` at the remembered
  `seq`: the head key is presenting a conflicting history;
- **not the direct successor / fork** — the next head's `prev` does not
  equal the remembered `root`;
- **stale / rollback** — the newest head's `seq` is behind the remembered
  `seq`;
- **gap** — the log skips a `seq` the witness never observed (`seq >
  last_seq + 1` with no intermediate head to countersign in order).

The witness also refuses to countersign any head whose primary signature
does not verify `valid` against the trust store: an unknown signer is
exit 72, a forged head or an unsigned head is exit 71, and a broken chain
is exit 80. It never countersigns over a different witness key's seal
(one slot, one witness).

**TOFU bootstrap.** On its first run for a registry the witness has no
memory. It verifies the chain as handed, countersigns the newest head (or
records an existing valid countersignature by its own key), and records
`(seq, root)`. The trust-store pin of the witness key and the
out-of-band publication of its fingerprint are the confirmation of the
witness's identity; the custody runbook
(`docs/registry-witness-custody.md`) owns the operator procedure and the
memory file's location and backup.

The log file is a head record per line, in `seq` order:

```
<registry>.log          (beside the registry it describes)
```

**Shared shape with the journal anchor log.** The audit ledger's
checkpoint anchor log (spec 40 §4.4) reuses this head-record shape and
this spec's RFC 6962 tree: `rows` becomes `lines`, an additive `head`
field carries the spec 40 §4.1 chain head, `root` is the RFC 6962 root
over the journal's first `lines` raw line bytes (without the record
terminator), and the signed payload's tag is
`tebako-journal-anchor-1`. The journal anchor is a separate file
dedicated to journal checkpoints; the grammars share the chain law
(`seq`/`prev`), the tree, and the signature discipline.

## 5. The verbs

```
tebako registry snapshot <alias|path> [--json] [--out <path>]
tebako registry log verify <log> [--registry <path>] [--json]
tebako registry log prove <log> --registry <path> --row <name>@<version>
               [--json] [--verify-root <hex>]
tebako registry log countersign <log>
               [--witness-key <keyid> | --witness-key-file <path>]
               [--registry-id <id>] [--memory <path>] [--json]
```

- **`snapshot`** renders §2's lines and root. `--out` writes them beside
  the registry for publication; without it they go to stdout (`--json`
  emits the document).
- **`log verify`** checks, in order: every head's signature; the `seq`
  continuity; the `prev` chain (a fork is named at the head where it
  happens); and — when `--registry` is given — whether the document IS the
  row set the newest head sealed, by RECOMPUTING THE ROOT from the
  document's canonical rows. One number answers both halves: if the roots
  agree, no row could have been added, removed or edited without moving it.
  A `rows` decrease is the mass-yank alarm and fails with exit 80,
  naming the head pair whose count fell (the head seals only the root
  and count; the vanished rows can be named by comparing the earlier
  published snapshot with the current one).
  The growth proof is the chain law — contiguous `seq`, the `prev` link,
  signatures over each head, and non-decreasing `rows` — not an RFC 6962
  consistency proof between snapshot roots, which does not exist because
  the snapshot's leaves are sorted and a new row inserts mid-list (§1).
  Amended 2026-11-27 (tebako#1103) — **the countersignature is verified
  with the primary, never instead of it.** Every countersigned head's
  `wsig` is checked against the pinned trust store exactly like its `sig`;
  the newest head carries a WITNESS VERDICT beside the signature verdict:
  - `witnessed` — the countersignature validates. Both orgs' keys sealed
    this checkpoint; forging it needs both.
  - `single-signature` — the head is signed but carries no
    countersignature. This is NAMED AS SUCH on the verify line and in the
    JSON document — the honest state of a pre-witness log and of a
    checkpoint the witness has not sealed yet. Never a failure by itself,
    and never silently read as witnessed: those are the two downgrade
    shapes, and both are forbidden.
  - `unknown-key` — the witness's key is not in the trust store
    (reported, never upgraded — §7's 72 row, mirrored).
  - `invalid` — the countersignature DOES NOT VALIDATE. A forged second
    signature is a forgery finding in its own right — §7's 71 class,
    named at the head as the COUNTERSIGNATURE, so a script tells a forged
    witness apart from a forged primary. It never degrades to
    `single-signature`: a torn or tampered slot is evidence, not absence.
  - `unsigned` — the head carries no signatures at all.
- **`log prove`** emits the inclusion proof for `--row` against the newest
  head, and one proof per matching row: a version is often several rows (one
  per platform), and hiding all but one would understate what the registry
  says. It needs `--registry` as well as `--row`, because the canonical line
  cannot be reconstructed from a name alone — the line IS what is proved.
  `--verify-root <hex>` checks the proof against a root the caller obtained
  out of band: a user holding ONE 32-byte value can prove a row's membership
  without trusting the download that carried it.
- **`log countersign`** (tebako#1294) is the witness side. It verifies the
  primary signature chain as `log verify` does and refuses any head whose
  signature does not verify `valid` (unknown signer exit 72, forged or
  unsigned head exit 71, broken chain exit 80). It loads the witness memory
  for the registry — `--registry-id` defaults to the log file's basename
  without `.log`, the memory path defaults to
  `$TEBAKO_HOME/witness/<registry-id>.yaml` and `--memory` overrides it —
  enforces §4's successor rule (split view, stale head, gap and non-successor
  each a named ledger finding, exit 80), countersigns every un-witnessed
  head from the remembered `seq + 1` through the newest with the witness key
  (`--witness-key <keyid>` reads `$TEBAKO_HOME/keys`, `--witness-key-file`
  takes an armored secret export), and writes the log and the memory file
  atomically (tmp + rename in the destination directory). Re-running on a
  log whose newest head already carries this witness key's valid
  countersignature is an idempotent success that advances the memory without
  rewriting the log. The memory document is:

  ```yaml
  schema_version: 1
  registries:
    <registry-id>:
      last_seq: <n>
      last_root: <sha256 hex>
      wkey: <keyid hex>
  ```
- **the checkpoint-note verbs** (tebako#1295, §8) carry the plural-witness
  layer:

  ```
  tebako registry log keygen --name <origin> --role <log|cosigner>
                 [--algorithm ed25519|ml-dsa-44] [--out <path>]
  tebako registry log note <log> --key-file <path> [--out <path>]
  tebako registry log verify-note <note> --log <log> [--key <vkey>]...
                 [--require-cosignatures <n>]
  tebako registry log cosign-note <note> --key-file <path> --tlog-key <vkey>
                 [--memory <path>] [--proof <path>] [--out <path>]
  tebako registry log consistency-proof <log> --from <m> --to <n>
                 [--old-root <base64>] [--new-root <base64>] [--out <path>]
  tebako registry log trust-note <vkey>
  ```

  `keygen` writes a mode-0600 note key — Ed25519 by default, ML-DSA-44
  with `--algorithm ml-dsa-44` (type 0x06) — and prints its vkey;
  `note` emits a C2SP `tlog-checkpoint` signed note over the head-record
  tree (`--out` writes the file; without it stdout is the note alone);
  `verify-note` checks the note's signatures against the trusted vkeys
  (`--key` and the `$TEBAKO_HOME/note-trust/*.vkey` pins) and the note's
  size and root against the log's head-record tree; `cosign-note` is the
  witness side, enforcing the per-origin memory and consistency proof
  before appending a type-0x04 cosignature line; `consistency-proof`
  emits (and optionally verifies) the RFC 6962 §2.1.2 proof between two
  head-record sizes; `trust-note` pins one vkey under
  `$TEBAKO_HOME/note-trust/`.

Output discipline follows the toolchain's rule: `--json` documents on
stdout alone (banner to stderr), human lines on stdout otherwise, exit
codes per §7.

## 6. The tombstone law

A row may leave a registry; it may not leave *silently*. The vocabulary
for leaving already exists and this spec does not invent a second one:
spec 04's row states (roadmap 85; extended by registry MINOR 13,
tebako#1353) are the tombstones — `status: withdrawn` refuses by name
(`WithdrawnPayload`), `status: quarantined` / `status: yanked` skip to a
healthy alternative or refuse by name (`QuarantinedPayload` /
`YankedPayload`, with reason, advisories and replacement), listing and
snapshot surfaces render the status verbatim, and release assets stay
immutable. Every non-active state keeps the row in the snapshot, so the
row count only falls on a forced delete — the mass-yank alarm.

Under the completeness law the ROW STAYS: `tebako registry retire` sets
`status: withdrawn` on the version instead of deleting it, so the next
snapshot renders the row as `withdrawn` and keeps it in the tree forever.
A registry whose rows only ever disappear is a registry nobody can audit.

Withdrawal is the only legal way for a name to stop resolving. A
tombstone keeps the row in the snapshot as `withdrawn`, so the row count
still never falls: `--force` removes a row outright — an operator may
need it — but the next `log verify` reports the row-count drop as the
mass-yank alarm (exit 80), naming the head pair whose count fell; a
forced removal is precisely the alarm the log exists to raise: never
quiet.

## 7. Named errors and exit codes

| code | class | meaning |
|-----:|-------|---------|
| 71 | `EX_TEBAKO_SIGNATURE` | a head's signature OR COUNTERSIGNATURE does not validate (tebako#1103 — the message names which: a forged witness never masquerades as a forged primary, and never degrades to `single-signature`); for the note verbs, a note signature or checkpoint cosignature from a trusted vkey does not validate, including an ML-DSA-44 (type 0x06) value of the wrong width, timestamp outside 63 bits, or a type-0x06 cosignature over a checkpoint carrying extension lines (tebako#1382) |
| 72 | `EX_TEBAKO_TRUST` | a head's signer key — the head key or the witness key — is not in the trust store (`unknown-key` in JSON; the chain is still reported); for `log countersign`, the primary signer is unknown (the witness never countersigns an unverified head); for the note verbs, no trusted vkey verifies the checkpoint or the required cosignature quorum is short |
| 80 | `EX_TEBAKO_LEDGER` | an integrity finding: a `seq` gap, a fork, a `prev` mismatch, a torn countersignature slot, a split view or non-successor refused by `log countersign`, a proof that does not verify, a row missing without a tombstone, or a tree/file inconsistency; for the note verbs, a malformed note, a split view or stale checkpoint refused by `cosign-note`, a plaintext-note/log mismatch, or a failing consistency proof (spec 40 §6's ledger class — both streams are record streams whose integrity findings are one kind of event) |
| 74 | `EX_TEBAKO_IO` | a log or registry cannot be read or written |
| 64 | `EX_USAGE` | unknown flag, unparseable row reference, `--verify-proof` without a proof source |

Every message names the row, the head, or the file — never "invalid input".

## 8. Plural witnesses: the head-record tree and checkpoint notes

(tebako#1295; design adopted from @joeartsea's review of tebako#1272.)
§4's `wkey`/`wsig` slot is the first-party witness: one second-org
OpenPGP signature inside the head record, governed by
`docs/registry-witness-custody.md`. External organizations countersign a
separate, standard artifact: a C2SP signed-note checkpoint over an
append-only tree of the heads. The two layers are additive; the head
record and its slot are unchanged.

### 8.1 The head-record tree

A second RFC 6962 tree (§3's hash discipline and fold), whose leaves are
the head payloads (§4's canonical signed payload bytes, in `seq` order):

```
leaf(i) = SHA-256(0x00 ‖ payload(head_i))     payload = §4's six-line string
root(n) = MTH(D[0:n])                          n = number of heads
```

`seq` must be 0..n-1 (`size = n = seq + 1` at the newest head) — a
leading gap makes the tree size a lie and is a named ledger finding.
Because appending a head appends one leaf, the tree is append-only by
construction: **RFC 6962 §2.1.2 consistency proofs exist** between any
two sizes `0 ≤ m ≤ n`, and `verify_consistency` checks that the old root
is a prefix of the new root (a proof that is short, long, mutated or
rebuilt against the wrong old/new root is a named ledger finding). The
empty tree (size 0) has the defined root `SHA-256("")` and needs an empty
proof; a proof verified from `m == 0` must name that defined root as the
old root (any other old root at size 0 is a ledger finding, and so is a
different new root when `m == n == 0`). `tebako registry log consistency-proof <log> --from <m> --to <n>`
emits the proof, one canonical-base64 hash per line (empty file for
`m == 0` or `m == n`); with `--old-root` and `--new-root` it verifies
the proof before emitting and fails (exit 80) if either root does not
rebuild.

### 8.2 The checkpoint note (C2SP `tlog-checkpoint`)

The checkpoint is a C2SP signed note (`c2sp.org/signed-note`) whose text
is the `tlog-checkpoint` form:

```
<origin>
<size>
<base64 root hash>
[extension lines, optional, non-empty]
<blank line>
— <key name> <base64(4-byte key id || signature value)>
[more signature lines — the multi-slot grammar]
```

- `origin` — the log's origin string, following C2SP's cosigner-name
  grammar: non-empty UTF-8, at most 255 bytes, no Unicode whitespace, no
  `+`, no control characters. The note signature's key name equals the
  origin.
- `size` — the head count as an ASCII decimal with no leading zeroes.
- `root` — the canonical base64 of the §8.1 tree root (32 bytes).
- Extension lines are accepted verbatim (non-empty) and covered by the
  Ed25519 signature inputs; they are NOT covered by an ML-DSA-44
  cosignature, so a checkpoint carrying extension lines cannot be signed
  or verified with type 0x06 (§8.3). This implementation emits none.
- The text is separated from its signature lines by the LAST empty line;
  the note ends in a newline; no ASCII control character other than
  newline may appear; base64 is canonical (re-encoding must reproduce
  the spelling); a duplicate (key name, key id) signature line is a
  named finding; at least one and at most 64 signature lines.
- The log's own signature is C2SP signature type **0x01** (Ed25519 over
  the note text bytes, RFC 8032). Its 4-byte key id is
  `SHA-256(name ‖ "\n" ‖ 0x01 ‖ 32-byte pubkey)[:4]`. The signature
  value is the 64-byte Ed25519 signature.

### 8.3 Cosignatures (C2SP `tlog-cosignature`)

Each invited witness adds one signature line: C2SP signature type
**0x04** (an Ed25519 checkpoint cosignature) or **0x06** (an ML-DSA-44
checkpoint cosignature, below). The Ed25519 form:

```
value = 8-byte big-endian timestamp ‖ 64-byte Ed25519 signature
signature input (each line newline-terminated):
  cosignature/v1
  time <timestamp decimal>
  <origin>
  <size>
  <base64 root>
  [extension lines, in order]
```

The cosigner name (key name) and 32-byte Ed25519 public key give the key
id `SHA-256(name ‖ "\n" ‖ 0x04 ‖ pubkey)[:4]`. Multiple witnesses each
append one line; the note format itself carries the multi-slot grammar.

**ML-DSA-44 checkpoint cosignatures (type 0x06, tebako#1382).** C2SP's
recommended algorithm for new deployments is FIPS 204 ML-DSA-44,
signature type **0x06** (`c2sp.org/tlog-checkpoint`,
`c2sp.org/tlog-cosignature`). The same type serves a log authenticating
itself — cosigner name = the log origin — and an arbitrary invited
cosigner; the verifier treats a trusted 0x06 key whose name equals the
checkpoint origin as the log signature, and any other 0x06 key as a
cosignature.

```
value = 8-byte big-endian timestamp ‖ 2420-byte ML-DSA-44 signature
signed message (TLS presentation language, RFC 9846 §3):
  uint8 label[12] = "subtree/v1\n\0"
  1-byte length ‖ cosigner name
  8-byte big-endian timestamp
  1-byte length ‖ log origin
  8-byte big-endian start        (0 for a checkpoint)
  8-byte big-endian end          (tree size)
  32-byte raw tree root
```

- The signature is FIPS 204 ML-DSA (pure, empty context); this
  implementation signs the deterministic variant (zero randomness), so a
  fixed seed, message and timestamp yield byte-identical signatures. The
  verifier accepts any valid FIPS 204 signature, deterministic or hedged
  (the C2SP Go reference note package emits hedged signatures).
- The public key is the 1312-byte ML-DSA-44 key; the vkey key material is
  `0x06 ‖ pubkey` (1313 bytes) and the key id is
  `SHA-256(name ‖ "\n" ‖ 0x06 ‖ 1312-byte pubkey)[:4]`.
- Extension lines are **not** part of the message: a checkpoint carrying
  extension lines cannot be cosigned by an ML-DSA-44 key (refused, exit
  80, `EXTENSIONS`) and a type-0x06 line over one does not verify (exit
  71, named). This follows `c2sp.org/tlog-checkpoint` ("ML-DSA-44
  checkpoint cosignatures don't sign the extension lines").
- Named refusals: a value whose length is not 2428 names the byte count
  and the expected width; a timestamp above 2^63−1 names the 63-bit POSIX
  range; a signature that does not validate rejects the note (exit 71);
  a key id mismatch is an unparseable vkey (exit 64); a type-0x06 vkey
  whose key blob is not 1 + 1312 bytes names the expected ML-DSA-44
  public key length (exit 64).
- Type **0x05** is RFC 6962 `TreeHeadSignature` (`c2sp.org/static-ct-api`)
  — a Certificate Transparency note signature, not an ML-DSA-44 note
  signature. There is no ML-DSA-44 note signature over the note text; the
  0x06 checkpoint cosignature above is the ML-DSA-44 note signature, and
  0x05 stays unimplemented.

### 8.4 Verifier keys and trust

A public key is a C2SP **vkey**: `<name>+<8-hex key id>+<base64(type ‖
pubkey)>` (type 0x01 or 0x04 with a 32-byte Ed25519 public key, or type
0x06 with a 1312-byte ML-DSA-44 public key; any other type, or a key
blob of the wrong width, is refused naming the type and expected
length). A key id that does not match the name, type and key hash is
refused. Verifiers trust vkeys from two sources:
pinned `$TEBAKO_HOME/note-trust/<sha256(name)[:8]>-<keyid hex>.vkey`
files (one vkey per file, written by `tebako registry log trust-note
<vkey>`) and `--key <vkey>` flags supplied out of band. Verification
follows `c2sp.org/signed-note`: signatures from unknown keys are ignored
(and counted, never upgraded); a signature whose (name, key id) matches a
trusted key MUST verify — a failure rejects the note as exit 71; a note
with no verified trusted log signature for its origin is exit 72. A
checkpoint's size and root must equal the log's head-record tree (exit 80
otherwise: a note for a different or tampered log). The verifier counts
the trusted valid cosignatures; `--require-cosignatures <n>` fails with
exit 72 when fewer than `n` verify. A 0-cosignature checkpoint is named
as such (`cosignatures: 0 (none)`) and is not a failure by default — the
honest single-signature state, mirroring §5.

### 8.5 The witness's memory

A C2SP witness keeps the latest checkpoint it observed and verified per
origin (`c2sp.org/tlog-witness`); refusing anything that is not consistent
with it is what makes the cosignature evidence. The memory document is
one small YAML file per origin,
`$TEBAKO_HOME/note-witness/<sha256(origin)[:12]>.yaml` (`--memory` overrides):

```yaml
schema_version: 1
origin: <origin>
last_size: <n>
last_root: <base64 root>
keyid: <cosigner key id hex>
```

`tebako registry log cosign-note <note> --key-file <path> --tlog-key
<vkey>` runs the witness flow and refuses, with named ledger findings
(exit 80): **STALE** (`size < last_size`), **SPLIT VIEW** (`size ==
last_size` with a different root), and a failing **consistency proof**
(`size > last_size`); a larger size without `--proof` is exit 64 (usage).
On success it appends this cosigner's line — type 0x04 for an Ed25519
cosigner key, type 0x06 for an ML-DSA-44 cosigner key (tebako#1382; a
checkpoint carrying extension lines is refused, exit 80, because type
0x06 does not cover them) — (a note already carrying this cosigner's
valid line is an idempotent success with the note unchanged) and writes
the memory atomically (tmp + rename, mode 0600). The first run for an
origin is TOFU: no memory record, the note is accepted after its log
signature verifies, and the record is written.
The cosigner never cosigns a note whose log signature does not verify
against the supplied `--tlog-key` (exit 72); a key with role `log` cannot
cosign (exit 64).

### 8.6 Note keys

Publishing or cosigning uses a note key file (one YAML document, mode
0600):

```yaml
schema_version: 1
name: <origin or cosigner name>
role: log            # log | cosigner
algorithm: ed25519   # ed25519 (0x01 log / 0x04 cosigner) | ml-dsa-44 (0x06)
seed: <base64 32-byte seed>
```

The signature type is a function of (role, algorithm): Ed25519 + `log` →
0x01, Ed25519 + `cosigner` → 0x04, ML-DSA-44 → 0x06 for both roles
(tebako#1382). A key file with no `algorithm:` line is an Ed25519 key
(the pre-amendment spelling); new `keygen` output always names the
algorithm. The seed is the 32-byte Ed25519 seed or the 32-byte FIPS 204
ML-DSA-44 keygen seed (the public key derives deterministically from it).

`tebako registry log keygen --name <name> --role <log|cosigner>
[--algorithm ed25519|ml-dsa-44] [--out <path>]` generates it (refusing to
overwrite an existing file), prints its vkey, and defaults to
`$TEBAKO_HOME/note-keys/<name hash>-<role>.key` (an ML-DSA-44 key
appends `-ml-dsa-44` so both algorithms can coexist for one name and
role). `--algorithm` defaults to `ed25519`. The note key is separate key
material from the OpenPGP head key and the OpenPGP witness key; custody,
rotation and revocation are in `docs/registry-witness-custody.md`.

### 8.7 Publishing a publicly witnessed checkpoint (the external step)

The product ships the verifier and witness flows; a checkpoint is
*publicly witnessed* only when the signatures on the published artifacts
come from keys held outside this repository's test tree. Two acceptance
paths exist, and both require an operator holding a real key in a
separate org's custody:

- **First-party second-org witness (tebako#1272).** The head log is
  published with `wkey`/`wsig` filled by the tebako-packages org's
  witness key, run on the witness machine with
  `tebako registry log countersign <log>` (the witness key never leaves
  that org's vault). The evidence is the published `<registry>.log`, the
  pinned head and witness public keys, and a
  `tebako registry log verify <log> --registry <registry>` transcript
  showing `signature valid, witness witnessed` and `log verify: sound`.
  A self-signed log (no `wkey`/`wsig`) names `single-signature` and does
  not satisfy the acceptance.
- **External C2SP witness (tebako#1295).** The operator publishes the
  signed note (`tebako registry log note`), the head log and the log's
  vkey; an invited organization holds its own cosigner note key and runs
  `tebako registry log cosign-note <note> --key-file <cosigner.key>
  --tlog-key <log vkey> [--proof <proof>]` against its per-origin
  memory. The evidence is the published note carrying a type-0x04
  cosignature line from that org, the witness org's vkey published out of
  band and pinned with `tebako registry log trust-note`, the previous
  checkpoint's size and root, the consistency-proof file from that size
  to the note's size, and a
  `tebako registry log verify-note <note> --log <log> --require-cosignatures 1`
  transcript showing `log signature: valid`, `cosignatures: 1
  (<witness org>)` and `the log matches the checkpoint`. The first
  cosign of an origin is TOFU; the out-of-band vkey publication is what
  confirms the witness's identity.

A cosignature line produced with a key generated inside the log
operator's own test or CI tree is a local test vector. It may be exercised
in tests, and a cosigned public log that uses such a key is a forgery of
the witnessing property — it must never be published or cited as the
evidence for tebako#1272 or tebako#1295. The step-by-step commands and
the artifact checklist are in `docs/registry-witness-custody.md` §6.

## 9. What this spec does not own

- Registry document grammar and the `signing:` block: spec 04 and spec 37.
- The signature mechanism and the trust store: spec 09.
- Publication cadence and hosting: spec 13 and spec 37. This spec says
  what a published log must satisfy, never when to publish one.
- Rotation of the head key: spec 09 §11's successor statement — a log
  signed under a successor key chains through `prev` like any other head.
- **Witness key custody** (tebako#1103): which org holds the witness key,
  which vault stores it, and how it rotates —
  `docs/registry-witness-custody.md` (the runbook; tamatebako holds the
  head key, tebako-packages holds the first witness key, two vaults, two
  operators). The plural-witness layer is §8's C2SP note format; its note
  keys' custody is in the same runbook; ML-DSA-44 cosignatures (C2SP
  type 0x06) are implemented in §8.3 (tebako#1382).

## 10. The signed index mirror (tebako#1348)

The git registry stays the SSOT. A **signed index mirror** is a static,
CDN-friendly *enumeration* surface built from registry documents: a
content-addressed set of immutable objects plus a small mutable pointer,
so a client can list and fetch registries without depending on raw
GitHub/API latency or rate limits. The mirror is an accelerator and a
cache, never an authority:

- **No default host.** A mirror is named explicitly — `mirror_index:` on
  a registry-book entry (spec 37 §2), `TEBAKO_MIRROR`, or a verb
  argument. No compiled-in endpoint exists, and none is inferred.
- **Never required.** An unreachable mirror falls back to the registry's
  own `ref:`; `TEBAKO_OFFLINE=1` still resolves from a `file://` mirror
  or the primary ref. There is never a silent fallback to unsigned data:
  a mirror that fails trust verification is a named refusal, reported
  before the fallback.
- **Any static host.** Cloudflare R2/Pages is one deployment; the format
  is ordinary files, so any HTTPS static file server (or a `file://`
  directory) can serve the same tree (§10.7).

### 10.1 The object tree

```text
v1/index.yaml                       mutable pointer (short TTL)
v1/snapshots/<sha256>.yaml          the signed root snapshot
v1/snapshots/<sha256>.yaml.sha256   per-object sha256 sidecar
v1/snapshots/<sha256>.yaml.asc      detached classical OpenPGP signature
v1/snapshots/<sha256>.yaml.pqc.asc  detached PQC arm (when the key has one)
v1/objects/<sha256>.yaml            one source registry document (exact bytes)
v1/objects/<sha256>.yaml.sha256
v1/objects/<sha256>.yaml.asc
v1/objects/<sha256>.yaml.pqc.asc
```

Every object's `<sha256>` is the digest of its exact bytes; its
`.sha256` sidecar is one coreutils line (`<hex>  <file name>`). Objects
are immutable: a build that finds an existing object whose bytes differ
from its address refuses to overwrite it (`MirrorObjectDigestMismatch`,
exit 80). There is no aggregate `SHA256SUMS` — every object carries its
own sidecars. The grammar is `docs/spec/schemas/index-mirror.yaml`.

The **pointer** (`v1/index.yaml`) is the only mutable file:

```yaml
schema_version: 1
kind: tebako-index-pointer
revision: 3
snapshot: <sha256 of the snapshot bytes>
```

The **snapshot** (`v1/snapshots/<sha256>.yaml`) is the signed root:

```yaml
schema_version: 1
kind: tebako-index-snapshot
revision: 3
source_commit: <informational git sha, optional>
registries:
  - name: <registry name>
    reference: <canonical registry reference>
    document: <sha256 of the exact registry-document bytes>
    rows: <canonical row count>
    root: <spec 41 §2 canonical snapshot root>
    states: {active: <n>, withdrawn: <n>, quarantined: <n>, yanked: <n>}
runtimes: [...]    # one row per runtime-line platform/variant arm
payloads: [...]    # one row per payload platform/variant arm
status: [...]      # every non-active version row (yank/quarantine/withdraw)
advisories: [...]  # each registry's advisory ledger block, verbatim
```

Each `runtimes:`/`payloads:` row carries the resolution fields of one
platform/variant arm: `kind`, `name`, `version`, `platform`, `sha256`,
`state`, optional `keyid`, `registry`, `artifact`, `release_ref`,
`entrypoints`, `runtime_requirement`, `abi`, `mirrors`, `oci`, `blksum`.
Every row is derived from the registry document by the same model the
resolver reads; the snapshot never invents a column. `status:` carries
every non-active row (`registry`, `kind`, `name`, `version`, `state`,
`reason`, `advisories`, `replacement`, `effective`, `status_signature`).
`advisories:` carries each registry's `advisories:` block verbatim.

### 10.2 Determinism (same inputs → same bytes)

`tebako registry index build` is deterministic for one input set, one
revision and one `source_commit`:

- registries sorted by canonical reference; rows sorted by
  `(kind, name, version, platform, registry)`; status rows by
  `(registry, kind, name, version)`; advisories by registry;
- no timestamps, host names, or absolute paths in any document;
- serialization is the toolchain's YAML emitter (serde_norway), so
  byte output and the snapshot digest are reproducible across hosts.

The revision rule: `--revision <n>` wins. Without it a fresh mirror
starts at 1; rebuilding an existing mirror keeps its revision when the
rendered snapshot bytes are byte-identical (an idempotent rebuild) and
advances by one otherwise. The pointer is written **last** — a pointer
never names an absent snapshot. Rollback is republishing an older
pointer; the older snapshot remains served because objects are never
rewritten.

Signing: the snapshot and every registry object are signed with the
release key. The classical arm is the key's `.asc`; a `.pqc.asc` arm is
written when the key carries a composite (or `--pqc-key` /
`--pqc-key-file` names a second key). `--key <keyid>` reads
`$TEBAKO_HOME/keys`; `--key-file` takes a secret export; absent both,
the press-local key is used. The signing key's public half is
registered in the host trust store by the signing lane (spec 09).

### 10.3 Verification (the client's contract)

`tebako registry index verify <mirror>` and every mirror-consuming
resolution perform, in order:

1. Parse the pointer: schema MAJOR must be 1 and `kind` must be
   `tebako-index-pointer`; `snapshot` must be a 64-hex sha256; the
   pointer must parse (`EX_TEBAKO_MANIFEST`, exit 65).
2. Fetch `v1/snapshots/<snapshot>.yaml`, hash it, and require the digest
   to equal the pointer's `snapshot` (`MirrorDigestMismatch`, exit 80);
   require its `.sha256` sidecar to parse and pin the same digest
   (`MirrorSidecarMissing` / `MirrorSidecarMalformed` /
   `MirrorDigestMismatch`, exit 80).
3. Parse the snapshot (schema MAJOR 1, `kind`
   `tebako-index-snapshot`); require `snapshot.revision` to equal the
   pointer's `revision` (`MirrorPointerMismatch`, exit 80).
4. Verify the snapshot's signature arms against the trust store. An
   invalid classical/PQC signature is exit 71
   (`MirrorSignatureInvalid` / `MirrorPqcSignatureInvalid`); an issuer
   absent from the trust store is exit 72 (`MirrorSignerUntrusted`). A
   present PQC arm on a build that cannot verify it fails closed under
   `require_signed` (`MirrorPqcUnverified`, exit 71) and is a loud note
   otherwise. An unsigned snapshot fails closed under `require_signed`
   (`UnsignedMirrorSnapshot`, exit 71) and is a loud note otherwise
   (unsigned is first-class).
5. Enforce revision monotonicity against the per-mirror state
   (§10.4) and the caller's `--min-revision`: revision below the last
   seen → `MirrorRevisionRollback` (exit 80); same revision with a
   different snapshot digest → `MirrorReplay` (exit 80).
6. For every registry object named by the snapshot: fetch
   `v1/objects/<document>.yaml`, require its hash and its sidecar to
   match `document`, verify its signature arms as above (unsigned
   class `UnsignedMirrorObject`), parse the document, verify its
   registry `status_signature` rows, and require the snapshot's
   `registries:` entry (`name`, `rows`, `root`, `states`) and the
   snapshot's `runtimes:`/`payloads:`/`status:`/`advisories:` sections
   for that registry to equal what the document yields
   (`MirrorObjectInconsistent`, `MirrorIndexMismatch`, exit 80).
   A status row the document declares but the snapshot omits is
   `MirrorYankSuppressed`; a disagreeing row is `MirrorStatusMismatch`;
   a missing object is `MirrorObjectMissing`.
7. Reject orphan rows: a row, status row or advisory block naming a
   registry the snapshot does not list (`MirrorIndexMismatch`, exit 80).
8. With `--registry <path>`: additionally compare against the local
   authoritative document. The mirror must carry the same snapshot root
   and row count or, failing that, must include every non-active row the
   local document declares with the same state and signed fields
   (`MirrorYankSuppressed` / `MirrorStatusMismatch`, exit 80). A mirror
   cannot suppress a signed yank/status revision.

`--state <path>` overrides the state-file location; `--no-record`
verifies without writing it; `--require-signed` (or
`TEBAKO_REQUIRE_SIGNED=1`) fails closed on unsigned arms; `--json`
emits the document (exit class per §7).

### 10.4 Replay and rollback memory

The verifier records, per mirror label (the canonical `file://` URL or
`https://` base), `$TEBAKO_HOME/mirrors/<16 hex of sha256(label)>.yaml`:

```yaml
schema_version: 1
kind: tebako-index-mirror-state
mirror: <label>
last_revision: <n>
last_snapshot: <sha256>
```

A mirror may serve an older signed snapshot — it is still validly signed
— so this memory is what refuses a downgrade: a lower revision is
`MirrorRevisionRollback` and a different snapshot at the same revision
is `MirrorReplay` (both exit 80). The state file is the mirror's
equivalent of §8.5's witness memory; `--no-record` skips writing it.

### 10.5 The verbs

```
tebako registry index build <registry>... --out <dir> [--revision <n>]
               [--source-commit <sha>] [--key <keyid> | --key-file <path>]
               [--pqc-key <keyid> | --pqc-key-file <path>] [--json]
tebako registry index verify <mirror> [--registry <path>] [--state <path>]
               [--min-revision <n>] [--require-signed] [--no-record] [--json]
tebako registry index resolve <mirror> --registry-ref <ref> [--out <path>]
               [--state <path>] [--require-signed] [--no-record] [--json]
```

- **`build`** reads each registry (local path or registry reference),
  verifies its signed status rows fail-closed, writes objects and the
  snapshot with sidecars and signatures, then writes the pointer.
- **`verify`** runs §10.3 and reports `index mirror verify: sound`
  (human) or the JSON document with `verdict: sound`, the signature
  description, registries, row counts and notes.
- **`resolve`** verifies the mirror and emits the exact bytes of the
  named registry document (`--out <path>` writes them atomically; the
  JSON document names the registry, document digest, rows and root).

A mirror argument in the verbs (and `TEBAKO_MIRROR`) is a `file://`
directory, an `https://` base URL, or a bare local directory path; an
`http://` mirror is refused as plaintext (exit 64), as is any other
scheme (exit 64). The trusted signing keys are the host trust store
(spec 09); no per-mirror key is embedded in a client.

### 10.6 Client selection and fallback

A registry-book entry (spec 37 §2) carries an optional
`mirror_index: <base>` (`file://` or `https://`; any other value is a
named config error, and there is no default host). `tebako add-registry
<ref> --mirror-index <base>` writes it.

`TEBAKO_MIRROR` selects the mirror for the process: `off` / `none` /
`disabled` / `0` disables every mirror; empty defers to the book; any
other value overrides the book for all registries.

When a registry resolves through the book and a mirror is selected, the
installer tries the mirror first (the full §10.3 verification + §10.4
state update) and journals `event=index-mirror-resolved`. A named mirror
refusal journals `event=index-mirror-refused` with the code and reason,
prints a note naming the mirror and the reason, and falls back to the
registry's own `ref:` (journalling `event=index-mirror-fallback`). If the
primary also fails, the error carries both failures. `TEBAKO_OFFLINE=1`
refuses a remote (`https://`) mirror as `Offline` and falls back; a
`file://` mirror remains usable offline.

Resolved registry bytes are the registry's own bytes: an artifact
resolved through a mirror is still verified against its signed sidecar
or digest by the normal install path (spec 04/09). The mirror never
changes what a row means.

### 10.7 Self-hosting

Any operator can host the format: run `tebako registry index build`
against the registry documents and publish `<out>` unchanged over HTTPS
(or expose it as a `file://` directory). Serve `v1/objects/**` and
`v1/snapshots/**` as immutable (long cache) and `v1/index.yaml` with a
short TTL; ETag, conditional GET, CORS and rate limiting are ordinary
HTTP server concerns. No signing key is ever placed in a serving layer
(Workers only serve bytes; snapshot signing happens in CI). A mirror is
selected only by explicit `mirror_index:` or `TEBAKO_MIRROR`, and its
correctness is enforced entirely by §10.3's client-side verification —
the host is not trusted.

### 10.8 Named errors (this section)

| class | exit | meaning |
|-------|-----:|---------|
| `MirrorMissing` | 69 | the mirror does not serve a required path (pointer or object) |
| `MirrorRegistryMissing` | 69 / 80 | `resolve`/install names a registry the mirror does not index (69); `verify --registry` names no registry matching the local document (80) |
| `MirrorObjectMissing` | 80 | the snapshot names a registry object the mirror does not serve |
| `MirrorSidecarMissing` / `MirrorSidecarMalformed` | 80 | a required `.sha256` sidecar is absent or not a coreutils sha256 line |
| `MirrorDigestMismatch` | 80 | an object's bytes, or its sidecar, disagree with its content address |
| `MirrorPointerMismatch` | 80 | pointer revision and snapshot revision disagree |
| `MirrorIndexMismatch` | 80 | the snapshot's rows, status, advisories or registry list disagree with its documents (or an orphan row exists) |
| `MirrorObjectInconsistent` | 80 | a snapshot registry entry disagrees with its document on `name`/`rows`/`root`/`states` |
| `MirrorYankSuppressed` / `MirrorStatusMismatch` / `MirrorAdvisoryMismatch` | 80 | the snapshot suppresses, alters or omits a status/advisory row its document declares |
| `MirrorRevisionRollback` / `MirrorReplay` | 80 | revision below the state/`--min-revision` floor, or a divergent snapshot at a seen revision |
| `MirrorSignatureInvalid` / `MirrorPqcSignatureInvalid` | 71 | a signature arm does not validate |
| `MirrorSignerUntrusted` | 72 | a signature arm's issuer is not in the trust store |
| `MirrorPqcUnverified` | 71 | a PQC arm is present but unverifiable on this build under `require_signed` |
| `UnsignedMirrorSnapshot` / `UnsignedMirrorObject` | 71 | unsigned snapshot/object refused under `require_signed` |
| `MirrorObjectDigestMismatch` | 80 | a build would overwrite an immutable object with different bytes |

`EX_TEBAKO_UNAVAILABLE` (69), `EX_TEBAKO_SIGNATURE` (71),
`EX_TEBAKO_TRUST` (72), `EX_TEBAKO_IO` (74) and `EX_USAGE` (64) keep
their §7 meanings.
