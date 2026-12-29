# Registry transparency — proving a registry only ever grew

A signature on a registry tells you who wrote the bytes in front of you. It
cannot tell you what was there last month. Yanking a row and re-signing is
indistinguishable from the row never existing, and every mirror is happy to
serve the smaller file — which makes "the registry shrank a little" the one
attack nobody notices.

`tebako registry log` closes that gap with an RFC 6962 Merkle log: one
canonical row per line, a root over them, and a chain of signed heads that
only moves forward.

## The snapshot

```console
$ tebako registry snapshot tpkg-registry.yaml
app hello@1.0.0 aarch64-macos aaaa… active -
app hello@1.0.0 x86_64-linux-gnu aaaa… active -
app hello@2.0.0 universal - active -
snapshot: 3 row(s), root f2d1141e9fe986cafc207751d70145176521e764494ab77b7d8bad50951342cb
```

Every row of the registry is one line, sorted by the line itself — reindent
or re-comment the YAML and the snapshot does not move. The columns:

| column | where it comes from |
|---|---|
| `kind`, `name@version` | the document, verbatim |
| `platform` | `universal`, a vcpkg triplet (`x86_64-linux-gnu`), or `<variant-id>:<platform>` for a `variants:` arm |
| `sha256` | the row's own digest; `-` for a universal row, whose bytes are anchored by the release's per-asset `.sha256` sidecars and attestation |
| `state` | `active`, or `withdrawn` — the tombstone |
| `keyid` | the row's declared signer, or `-` |

`--out <path>` writes the lines beside the registry for publication;
`--json` gives the document with the `root`.

## The head

Each published snapshot is appended to a log as one signed head:

```
0 ts=1761000000 root=f2d1141e… rows=3 prev=- key=abcdef0123456789 sig=… wkey=0123456789abcdef wsig=…
```

`prev` is the previous head's root, so heads chain and the log can only
grow. A head whose `prev` does not match is a **fork**, named at the head
where it happens: nothing after it can be trusted. That chain law —
contiguous `seq` from `0`, the `prev` link, both signatures, and a
non-decreasing `rows` count — is the append-only proof. A log that starts
at a later `seq` is a leading gap and a finding. An RFC 6962 consistency proof
between two snapshot roots is not available, because the snapshot's leaves
are sorted by the row line and a new row inserts in the middle.

`wkey`/`wsig` are the **countersignature slot** (tebako#1103): a second
key, held under a separate org's custody, signs the same checkpoint
payload the head key signed. Unilateral trust becomes witnessed trust —
forging a checkpoint now needs both orgs' keys. The witness for the
project's own registries is the tebako-packages org (tamatebako holds
the head key); the full custody runbook — which vault, and how the
witness key rotates — is `docs/registry-witness-custody.md`.

## Witnessing a checkpoint

The witness (the second org's key) countersigns with
`tebako registry log countersign`, which checks the primary chain and the
witness's own memory before it signs:

```console
$ tebako registry log countersign tpkg-registry.log --witness-key <keyid>
tpkg-registry.log: countersigned head 12 with witness key 0123456789abcdef (registry tpkg-registry)
witness memory: tpkg-registry at head 12 root 7c1e… (…/.tebako/witness/tpkg-registry.yaml)
```

The witness remembers the last head it countersigned for each registry
(`$TEBAKO_HOME/witness/<registry-id>.yaml`). A new head is accepted only
as the direct successor of that remembered head, or as a catch-up run of
direct successors. A **split view** (a different root at the remembered
`seq`), a **stale** head (behind the remembered `seq`), a **gap** (a
skipped `seq`) and a **non-successor** are each refused with a named
ledger finding and exit 80. The witness also refuses to countersign a head
whose primary signature does not verify `valid` (unknown signer exit 72,
forged or unsigned head exit 71). Re-running on an already countersigned
head is an idempotent success. The first run for a registry is TOFU: it
verifies the chain, countersigns the newest head, and records it.

## Plural witnesses: C2SP checkpoint notes

The `wkey`/`wsig` slot is one witness. External organizations cosign a
separate, standard artifact instead: a **C2SP signed-note checkpoint**
(`c2sp.org/tlog-checkpoint`) over the **head-record tree**, an RFC 6962
tree whose leaves are the head payloads in `seq` order. Because that tree
is append-only by construction, RFC 6962 consistency proofs exist between
any two sizes, and any C2SP witness can cosign a checkpoint without
knowing anything about registry rows or OpenPGP.

```console
$ tebako registry log keygen --name example.com/registry-log --role log --out log.key
wrote note key log.key (example.com/registry-log log ed25519): keyid 1a2b3c4d
vkey: example.com/registry-log+1a2b3c4d+AQ…
$ tebako registry log note tpkg-registry.log --key-file log.key --out tpkg-registry.note
checkpoint note for example.com/registry-log: size 12, root 7c1e… (tpkg-registry.note)
$ tebako registry log trust-note example.com/registry-log+1a2b3c4d+AQ…
pinned note key example.com/registry-log (1a2b3c4d) at ~/.tebako/note-trust/…
```

The note text is the origin, the tree size, the base64 root, and a note
signature line (C2SP signature type 0x01, Ed25519; a `--algorithm
ml-dsa-44` log key signs it with type 0x06 instead). A witness gets its
own cosigner key with `--role cosigner` — Ed25519 by default (type
0x04), or `--algorithm ml-dsa-44` for the C2SP-recommended ML-DSA-44
checkpoint cosignature (type 0x06, a `CosignedSubtree` signature that
does not cover extension lines). Its vkey is pinned by verifiers and it
adds one timestamped cosignature line per checkpoint:

```console
$ tebako registry log consistency-proof tpkg-registry.log --from 11 --to 12 --out proof.txt
consistency proof from size 11 to size 12: 3 hash(es) (proof.txt)
$ tebako registry log cosign-note tpkg-registry.note --key-file cos.key \
      --tlog-key example.com/registry-log+1a2b3c4d+AQ… --proof proof.txt --out tpkg-registry.note
checkpoint example.com/registry-log (size 12, root 7c1e…): cosigned by example.com/witness (5e6f7a8b, ed25519) at 1761000000
$ tebako registry log verify-note tpkg-registry.note --log tpkg-registry.log --require-cosignatures 1
checkpoint example.com/registry-log: size 12, root 7c1e…
  log signature: valid (example.com/registry-log, keyid 1a2b3c4d, ed25519)
  cosignatures: 1 (example.com/witness (5e6f7a8b, ed25519))
  the log matches the checkpoint
```

The witness remembers the last checkpoint it cosigned for each origin
(`$TEBAKO_HOME/note-witness/<hash>.yaml`): a smaller size is **STALE**, a
different root at the same size is **SPLIT VIEW**, and a larger size
needs a consistency proof from the remembered root (`--proof`), so a
cosigner never signs a history it did not see extend the one it did. The
first cosign of an origin is TOFU. Verification follows C2SP: signature
lines from unknown keys are ignored, a signature from a pinned key that
does not verify rejects the note (exit 71), and a note with no trusted
log signature — or fewer cosignatures than `--require-cosignatures` — is
the trust class (exit 72). A note whose size or root does not equal the
log's head-record tree is exit 80.

## Verifying

```console
$ tebako registry log verify tpkg-registry.log --registry tpkg-registry.yaml
tpkg-registry.log: 1 head(s), signature valid, witness witnessed
  the registry IS head 0: 3 rows, root f2d1141e…
log verify: sound
```

Both signatures are checked on every countersigned head, never one
instead of the other. A head sealed by the head key alone is **named a
single-signature checkpoint** on the verify line and in the JSON
document — the honest state of a pre-witness log, never silently read as
witnessed, and never a failure by itself. A countersignature that does
not validate is a forged second signature: it fails with the same
signature class as a forged primary (exit 71), named as the
COUNTERSIGNATURE, so a script can tell the two apart.

Compare the **root** and you get two answers at once: every row in the file
is in the tree, and no row was added or removed — because either would move
the root. When they disagree, you get the sentence that matters:

```
the registry is NOT what head 0 sealed: it holds 2 rows (root bbc2…)
but the head was sealed over 1 rows (root f67b…) — a row was added,
removed or edited after the seal
```

Exit codes separate the classes: `0` sound, `80` an integrity finding
(gap, fork, mismatch, a row-count drop between heads, a torn
countersignature slot, a proof that does not verify, or a witness-memory
refusal), **`71` a head whose signature or countersignature does not
validate** — a forged head is a different event from a broken chain — and
`72` a signer key that is not in the trust store.

## Proving one row

Sometimes you have one row and no registry:

```console
$ tebako registry log prove tpkg-registry.log --registry tpkg-registry.yaml --row hello@1.0.0
app hello@1.0.0 aarch64-macos …: 2 level(s), root f2d1141e…
app hello@1.0.0 x86_64-linux-gnu …: 2 level(s), root f2d1141e…
proof against the newest head root f2d1141e…: verified
```

`--verify-root <hex>` checks the proof against a root you obtained out of
band — the case that matters. A holder of one 32-byte value should never
have to trust the download that carried the row: the proof is `log2(n)`
hashes, and a third party can check it with the published algorithm.

## Withdrawal is the only way out

A row may leave a registry; it may not leave silently. `tebako registry
retire` sets `status: withdrawn` instead of deleting, so the row stays in
the snapshot forever and the tree keeps covering it (the row count never
falls). Deleting a row outright still works with `--force`, and the next
`log verify` reports the row-count drop as the mass-yank alarm (exit 80,
naming the head pair whose count fell) — a forced removal is exactly the
alarm this log exists to raise.

## The signed index mirror

The git registry stays the SSOT; a **signed index mirror** is a static,
cacheable enumeration surface built from registry documents. It is
content-addressed and immutable, and it has no default host — you name
one explicitly (`mirror_index:` on a registry-book entry, `TEBAKO_MIRROR`,
or a verb argument) or none is used.

```console
$ tebako registry index build tpkg-registry.yaml --out ./index
built index mirror ./index: revision 1, snapshot 1f0a…
  signed: classical trust …
$ tebako registry index verify ./index --registry tpkg-registry.yaml
./index: revision 1, snapshot 1f0a…
  signature: classical trusted …
  registry …: 3 row(s), root f2d1141e…
index mirror verify: sound
```

The tree is `v1/index.yaml` (the small mutable pointer), immutable
`v1/snapshots/<sha256>.yaml` (the signed root snapshot) and
`v1/objects/<sha256>.yaml` (each source registry document), every object
with its `.sha256` sidecar and classical `.asc` (plus optional `.pqc.asc`)
signature. Verification checks the pointer, the snapshot digest and
signature, revision monotonicity against `$TEBAKO_HOME/mirrors/<hash>.yaml`
(so a mirror can never walk a client back to a pre-yank revision), every
object digest/sidecar/signature, and the snapshot's rows and status
against the documents it indexes — a mirror cannot suppress a signed
yank (`MirrorYankSuppressed`).

Any static HTTPS file server (or a `file://` directory) can host the
tree; no signing key belongs in the serving layer. A Cloudflare R2
bucket behind a Worker or Pages domain is one deployment: publish
`<out>` under one prefix, serve `v1/objects/**` and `v1/snapshots/**`
with `Cache-Control: public, max-age=31536000, immutable` and
`v1/index.yaml` with a short TTL (60 s), and let the Worker GET bytes —
signing happens in CI before upload, and the client verifies everything
it fetches. A scheduled CI job rebuilds the mirror and fails when the
snapshot digest differs from the published one (deterministic build =
drift check), then republishes the pointer. `tebako install` tries the
mirror first when one is configured and falls back to the registry's
own ref on a named refusal, journalling `index-mirror-refused` and
`index-mirror-fallback`. Set `TEBAKO_MIRROR=off` to disable mirrors.

## Reference

- `tebako registry index build <registry>... --out <dir> [--revision <n>] [--source-commit <sha>] [--key <keyid> | --key-file <path>] [--pqc-key <keyid> | --pqc-key-file <path>] [--json]`
- `tebako registry index verify <mirror> [--registry <path>] [--state <path>] [--min-revision <n>] [--require-signed] [--no-record] [--json]`
- `tebako registry index resolve <mirror> --registry-ref <ref> [--out <path>] [--state <path>] [--require-signed] [--no-record] [--json]`
- `tebako add-registry <ref> --mirror-index <file:// | https:// base>`
- `tebako registry snapshot <path-or-url> [--json] [--out <path>]`
- `tebako registry log verify <log> [--registry <path>] [--json]`
- `tebako registry log prove <log> --registry <path> --row <name>@<version> [--json] [--verify-root <hex>]`
- `tebako registry log countersign <log> (--witness-key <keyid> | --witness-key-file <path>) [--registry-id <id>] [--memory <path>] [--json]`
- `tebako registry log keygen --name <origin> --role <log|cosigner> [--algorithm ed25519|ml-dsa-44] [--out <path>] [--json]`
- `tebako registry log note <log> --key-file <path> [--out <path>] [--json]`
- `tebako registry log verify-note <note> --log <log> [--key <vkey>]... [--require-cosignatures <n>] [--json]`
- `tebako registry log cosign-note <note> --key-file <path> --tlog-key <vkey> [--memory <path>] [--proof <path>] [--out <path>] [--json]`
- `tebako registry log consistency-proof <log> --from <m> --to <n> [--old-root <base64>] [--new-root <base64>] [--out <path>] [--json]`
- `tebako registry log trust-note <vkey> [--json]`
- Normative contract: `docs/spec/41-registry-transparency.md` (§10 for
  the index mirror), `docs/spec/schemas/registry-log.yaml` and
  `docs/spec/schemas/index-mirror.yaml`.
