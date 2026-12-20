# 41 — Registry transparency: completeness proofs for the public fabric

**Status: SHIPPED** (the RFC 6962 tree, the canonical rows, and §5's
three verbs — `registry snapshot`, `registry log verify`, `registry log
prove` — are in tebako-cli; tebako#887, 17 tests). Amended 2026-11-27
(tebako#1103 — +5 unit tests and 3 golden transcript fixtures, 25
tests): §4's checkpoint gains the countersignature slot — a second key
held under a SEPARATE org's custody witnesses each head (the sigstore
witness pattern: unilateral trust becomes witnessed trust); §5's
verification checks BOTH signatures and names a single-signature
checkpoint as such, never silently downgraded.

## 1. The property nobody has

A signature over a registry proves that whoever holds the key wrote
*those bytes*. It says nothing about what was there last month. Yanking a
row and re-signing is indistinguishable from the row never existing, and
that is the one attack a mirror cannot detect: every mirror is happy to
serve the smaller file.

Completeness is the missing property, and it needs machinery rather than
good intentions:

- **append-only**: the registry's history is a log that only grows;
- **provable**: one row's presence is provable without shipping the log;
- **auditable**: a row that disappeared without saying so is a NAMED
  alarm, not a diff somebody has to notice.

The machinery is an RFC 6962-shaped Merkle log (Certificate Transparency's
shape) because it is the one construction third-party tooling already
implements: inclusion proofs of `log2(n)` hashes, and a chain of heads
that proves the log only grew.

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
| `state` | `active`, or `withdrawn` — spec 04's `status:` value verbatim, never a second spelling (§6) |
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
  reference, not a hash; the anchor is the release's `SHA256SUMS` plus its
  attestation). Such a row renders `-`, and that is the honest value: this
  log proves the ROW SET is complete, while the release's own sums and
  attestations prove the BYTES. A `?sha256=` pin inside the ref, when
  present, is rendered as that pin.
- **`state`** — spec 04's `status:` verbatim (`withdrawn` when yanked),
  `active` when absent. Never a second vocabulary (§6).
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
  error: the log was edited).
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
  slot, one witness: plural invited witnesses are the documented end-state
  (§8), and their grammar is their own amendment, not a guess here.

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

Output discipline follows the toolchain's rule: `--json` documents on
stdout alone (banner to stderr), human lines on stdout otherwise, exit
codes per §7.

## 6. The tombstone law

A row may leave a registry; it may not leave *silently*. The vocabulary
for leaving already exists and this spec does not invent a second one:
spec 04's `status: withdrawn` (roadmap 85) is the tombstone — the resolver
refuses a withdrawn row by name (`WithdrawnPayload`), listing surfaces
render it as withdrawn, and release assets stay immutable.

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
| 71 | `EX_TEBAKO_SIGNATURE` | a head's signature OR COUNTERSIGNATURE does not validate (tebako#1103 — the message names which: a forged witness never masquerades as a forged primary, and never degrades to `single-signature`) |
| 72 | `EX_TEBAKO_TRUST` | a head's signer key — the head key or the witness key — is not in the trust store (`unknown-key` in JSON; the chain is still reported) |
| 80 | `EX_TEBAKO_LEDGER` | an integrity finding: a `seq` gap, a fork, a `prev` mismatch, a torn countersignature slot, a proof that does not verify, a row missing without a tombstone, or a tree/file inconsistency (spec 40 §6's ledger class — both streams are record streams whose integrity findings are one kind of event) |
| 74 | `EX_TEBAKO_IO` | a log or registry cannot be read or written |
| 64 | `EX_USAGE` | unknown flag, unparseable row reference, `--verify-proof` without a proof source |

Every message names the row, the head, or the file — never "invalid input".

## 8. What this spec does not own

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
  operators). **Plural invited witnesses** — external organizations
  countersigning the same checkpoints — are the documented end-state;
  their multi-slot grammar is its own amendment when the first external
  witness joins.
