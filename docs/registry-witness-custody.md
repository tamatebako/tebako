# Registry witness key custody (spec 41 §4 and §8, tebako#1103, tebako#1295)

The operational runbook for the transparency log's **witness keys**: the
OpenPGP witness key that countersigns every log head (spec 41 §4), and
the note keys (Ed25519 or ML-DSA-44) through which the log publishes C2SP
signed-note checkpoints and invited organizations cosign them (spec 41 §8). One log,
more than one witness: a compromised or coerced signer in ONE org can no
longer fork the log alone.

This document owns the custody facts; spec 41 owns the wire format and
the verification rule; spec 09 owns the signature mechanism and the
trust store. Where those are silent here, they are silent by design —
never improvised around.

## 1. Who holds which key

| key | org | role | custody |
|-----|-----|------|---------|
| **head key** | `tamatebako` | signs each checkpoint (spec 41 §4's `sig`) | the registry's `signing:` block declares the public half (spec 09 §9.1); the secret half is the org's release signing subkey, held as a passphrase-protected export in the **tamatebako org's CI secrets vault** — the same custody `docs/root-ceremony.md` §7 wires for release signing |
| **witness key** | `tebako-packages` | countersigns each checkpoint (`wkey`/`wsig`) | the secret half lives ONLY in the **tebako-packages org's CI secrets vault**, as a passphrase-protected armored export; the org's registry release flow performs the countersignature |
| **log note key** | `tamatebako` | signs the C2SP `tlog-checkpoint` signed note (spec 41 §8; Ed25519 type 0x01, or ML-DSA-44 type 0x06 with `--algorithm ml-dsa-44`) | a note key file (`role: log`, mode 0600) held in the **tamatebako org's secrets vault**; its C2SP vkey is published with the note |
| **cosigner note keys** | each invited witness org | signs timestamped C2SP checkpoint cosignatures (spec 41 §8; Ed25519 type 0x04, or ML-DSA-44 type 0x06 — C2SP's recommended algorithm) | a note key file (`role: cosigner`, mode 0600) held ONLY in that organization's vault; its vkey is published out of band and pinned by verifiers |

The two keys never share a vault, an operator, or a machine. That
separation is the entire security property: whichever single org is
compromised, the other org's signature still fails to validate on a
forged checkpoint, and `registry log verify` names the forgery (exit
71). Adding a second signature inside ONE org would be ceremony, not
witnessing — the custody split is what makes the countersignature mean
anything.

**External invited witnesses** are spec 41 §8's C2SP checkpoint-note
layer: the log publishes a signed `tlog-checkpoint` note over the
head-record tree, and every invited organization adds its own cosignature
line with its own cosigner key (Ed25519 type 0x04 or ML-DSA-44 type 0x06).
The first witness remains the
tebako-packages org — first as the OpenPGP `wkey`/`wsig` countersignature
and, once the note lane is enabled, as the first C2SP cosigner too. Each
external organization's cosigner key is separate key material: its vkey
is published out of band and pinned by verifiers, and it never shares a
vault with any other org's key.

## 2. The in-machine store shape (mirrors the head key's)

On any machine that produces or verifies checkpoints, both keys ride the
ONE documented store — the witness key gets no new store of its own:

- **Secret half** (producers only): `$TEBAKO_HOME/keys/<keyid>.key`,
  armored, mode `0600` on unix — the exact layout
  `tebako_signer::secret_key_by_keyid` reads for the head key. A
  producer-side machine holds the head key OR the witness key, never
  both: the registry operator's signer machine and the witness's
  countersigning machine are different machines in different orgs.
- **Public half** (every verifier): pinned as
  `$TEBAKO_HOME/trust/<FINGERPRINT>.pub`, one armored public key per
  file — spec 09 §9.1's pin layout, concatenated into the verification
  keyring beside the trusted keyring. The witness's fingerprint is
  published out of band (the tebako-packages org's `.github` repository
  and the well-known page, spec 09 §9's channels) so the pin is a TOFU
  confirmation, never a blind fetch.
- A checkpoint whose `wkey` is absent from the trust store verifies as
  `unknown-key` — reported, never upgraded to trusted (spec 41 §5).
- **Witness memory** (the witness machine ONLY, spec 41 §4, tebako#1294):
  `$TEBAKO_HOME/witness/<registry-id>.yaml`, mode `0600` on unix, holding
  the last head the witness countersigned for each registry:

  ```yaml
  schema_version: 1
  registries:
    <registry-id>:
      last_seq: <n>
      last_root: <sha256 hex>
      wkey: <keyid hex>
  ```

  `--memory <path>` overrides the location; `--registry-id` defaults to the
  log file's basename without `.log`. The file is written atomically (tmp +
  rename in the destination directory) by `tebako registry log countersign`
  and is backed up with the witness key's vault export. It never leaves the
  witness machine, and the head-key machine never holds a copy: the value
  is what lets the witness refuse a conflicting history (spec 41 §4).

**The spec 41 §8 note layer adds three stores** (all under `$TEBAKO_HOME`,
all separate from the OpenPGP key stores):

- **Note key files** (producers only): `$TEBAKO_HOME/note-keys/<name
  hash>-<role>.key` by default (`--out <path>` overrides; `tebako registry
  log keygen --name <name> --role <log|cosigner> [--algorithm
  ed25519|ml-dsa-44]` creates it), mode `0600`
  on unix, one YAML document (`schema_version: 1`, `name`, `role`,
  `algorithm`, `seed` — spec 41 §8.6; `--algorithm ml-dsa-44` writes a
  type-0x06 ML-DSA-44 key, the default is `ed25519`). The log note key is held by tamatebako; each
  invited witness's cosigner key is held by that witness. The keygen
  command prints the C2SP vkey (`<name>+<keyid>+<base64(type||pubkey)>`) —
  the public artifact to publish.
- **Pinned verifier keys** (every verifier): `$TEBAKO_HOME/note-trust/
  <sha256(name)[:8]>-<keyid hex>.vkey`, one vkey per file, written by
  `tebako registry log trust-note <vkey>` and announced out of band, like
  the OpenPGP trust pins. The verifier also accepts out-of-band `--key
  <vkey>` flags.
- **Note witness memory** (a cosigning witness machine only, spec 41
  §8.5): `$TEBAKO_HOME/note-witness/<sha256(origin)[:12]>.yaml`, mode
  `0600`, one record per origin (`origin`, `last_size`, `last_root`,
  `keyid`) — the C2SP witness's "latest checkpoint observed and verified".
  `--memory <path>` overrides it; `tebako registry log cosign-note`
  writes it atomically and it is backed up with the cosigner key.

## 3. The countersigning flow

1. The registry operator (tamatebako) appends the head, signs it with
   the head key, and stages the log for publication.
2. The witness flow (tebako-packages) runs
   `tebako registry log countersign <log>` with the witness key. It reads
   the SAME canonical payload — `tebako-registry-log-1\n<seq>\n<ts>\n<root>\n<rows>\n<prev>\n`
   — byte-exact from the head record, never re-derived, verifies the
   primary signature and the `prev` chain against the trust store, and
   checks the witness memory (spec 41 §4) BEFORE signing: the next head
   must be the direct successor of the last countersigned head
   (`seq = last_seq + 1`, `prev = last_root`). A conflicting head at the
   same `seq` (split view), a stale head, a gap and a non-successor are
   each refused with a named ledger finding (exit 80). Only then does it
   countersign with the witness key and fill the `wkey`/`wsig` slot,
   advancing the memory for every countersigned head.
3. Publication happens only after the slot is filled. A checkpoint
   published without it is not wrong — `log verify` names it
   `single-signature` and the chain still reads sound — but it is the
   honest signal that the witness step did not run, and operators treat
   a sustained streak of single-signature heads as the witness flow's
   own alarm (the witness is down or declined to sign), not as the new
   normal.

4. The C2SP checkpoint note (spec 41 §8) carries the same log to any
   number of witnesses. The operator runs `tebako registry log note <log>
   --key-file <log-note.key> --out <log>.note` to publish the signed
   `tlog-checkpoint` over the head-record tree. An invited witness runs
   `tebako registry log cosign-note <note> --key-file <cosigner.key>
   --tlog-key <log vkey>` — TOFU on its first sight of the origin, and
   with `--proof <file>` (from `tebako registry log consistency-proof
   <log> --from <old size> --to <new size>`) on every extension the
   memory knows. Verifiers run `tebako registry log verify-note <note>
   --log <log> --require-cosignatures <n>` against the pinned vkeys.

A witness NEVER countersigns a head whose primary signature or chain it
cannot verify, and a note cosigner NEVER cosigns a checkpoint whose log
signature (against the configured `--tlog-key`) or consistency proof it
cannot verify. Countersigning blind would invert the pattern: the
witness's "I saw this checkpoint" would mean "I checked nothing".

**TOFU bootstrap.** On the first run for a registry the witness memory
has no record. The witness verifies the chain as handed, countersigns the
newest head (or records an existing valid countersignature by its own
key), and writes `(last_seq, last_root, wkey)`. The witness key's
fingerprint published out of band (the trust-store pin) is the
confirmation of the witness's identity; there is nothing else a first run
can anchor against, so the operator performs the first countersign on a
head whose primary signature has already been verified against the pinned
head key, and backs up the memory file before and after.

## 4. Rotation (successor and revocation)

Rotation follows spec 09 §8's shape — pre-made, rehearsed, never drafted
under attack:

- **Successor statement.** The witness key rotates by a successor
  statement (`TEBAKO-ROOT-SUCCESSOR-V1` format, the predecessor
  authorizing the successor), pre-made at key creation and stored with
  the private half in the tebako-packages vault. On rotation the new
  public key is re-pinned (the trust store entry is per fingerprint, so
  rotating leaves the old pin in place for verifying OLD heads and adds
  the new pin for new ones) and the change is announced out of band.
- **Old heads never re-sign.** A head countersigned by the old witness
  key stays valid under the old key's pin; rotation moves only NEW
  checkpoints onto the successor. The `prev` chain is unaffected —
  rotation is a trust-store event, not a log-format event, exactly like
  spec 41 §9's head-key rotation.
- **Revocation.** A compromised witness key is revoked by the pre-made
  self-revocation (`TEBAKO-ROOT-REVOCATION-V1`, `reason: compromise`),
  published to the same successors directory consumers apply (fail
  closed, `RevokedKey`, exit 72). Heads it honestly countersigned before
  the compromise are not evidence of anything new; heads it
  "countersigns" after are forgeries and verify as the 71 class.
- **Note keys (spec 41 §8).** The Ed25519 and ML-DSA-44 note keys rotate the same way:
  the new note key's vkey is pinned (`tebako registry log trust-note
  <vkey>`) while the old vkey's pin stays for verifying older notes, and
  the witness memory records the cosigner key id next to `last_size`/
  `last_root` so a rotation is visible in the record. Old notes are never
  re-signed; a new note at the same size under a successor cosigner is
  still the same checkpoint if its root matches.
- **The drill.** The rotation and revocation drills run on a scratch
  trust store before the first witnessed release and re-run on the
  orgs' ceremony cadence — the same rehearsal rule
  `docs/root-ceremony.md` §8 applies to the root: the worst day must be
  a publishing exercise, not a drafting exercise.

## 5. What never leaves the vault

The witness key's private half, its passphrase, the unpublished
successor statement, and the unpublished revocation; the note keys'
32-byte seeds. The OpenPGP fingerprints and armored public keys,
the C2SP vkeys, the signed checkpoints and the per-origin witness memory
(the last size/root the witness cosigned) are the public artifacts; the
note witness memory itself stays on the witness machine like the OpenPGP
witness memory. Exposure of
anything else is itself the incident the revocation exists for — and
because the head key lives in a DIFFERENT org's vault, even that
incident cannot fork the log: it can only stop the witnessing, which
the `single-signature` verdict names out loud.

## 6. The public-log runbook and evidence checklist

The verifier and witness flows ship with the product, but a *publicly
witnessed* checkpoint needs real keys held in the two orgs' vaults. This
section is the exact procedure for producing the evidence
tebako#1272 and tebako#1295 ask for; a signature minted with a key
generated inside the log operator's test or CI tree is a test vector and
must never be published or cited as that evidence.

### 6.1 Path A — the second-org OpenPGP countersignature (tebako#1272)

Prerequisites: the tamatebako head key and the tebako-packages witness
key are provisioned in their separate vaults (§1), and both public keys
are published out of band.

1. On the **tamatebako** signer machine, sign the new head with the head
   key as usual and stage `<registry>.log` for publication (unwitnessed:
   `wkey`/`wsig` are `-`/`-`).
2. On the **tebako-packages** witness machine, pin the head key once
   (`tebako keys import head.pub.asc`), keep the witness secret only in
   that machine's store/vault, and countersign the staged log:

   ```console
   $ tebako registry log countersign tpkg-registry.log \
       --witness-key-file <witness-secret.asc> \
       --registry-id tpkg-registry
   tpkg-registry.log: countersigned head <n> with witness key <keyid> (registry tpkg-registry)
   witness memory: tpkg-registry at head <n> root <root> (<TEBAKO_HOME>/witness/tpkg-registry.yaml)
   ```

   The witness memory (`$TEBAKO_HOME/witness/tpkg-registry.yaml`) is
   backed up with the witness key's vault export; if the memory already
   points at an earlier head, `countersign` refuses `SPLIT VIEW`,
   `STALE`, `GAP` or `NOT THE DIRECT SUCCESSOR` with exit 80 and leaves
   the log untouched.
3. Publish the countersigned `<registry>.log` and the witness public key
   (out of band, §1). A verifier pins both public keys
   (`tebako keys import head.pub.asc`, `tebako keys import
   witness.pub.asc`) and runs:

   ```console
   $ tebako registry log verify tpkg-registry.log --registry tpkg-registry.yaml
   tpkg-registry.log: <n+1> head(s), signature valid, witness witnessed
     the registry IS head <n>: <rows> rows, root <root>
   log verify: sound
   ```

**Evidence for tebako#1272:** the published `<registry>.log` (URL and
sha256), the published head and witness public keys with their
fingerprints and the out-of-band announcement, and the `log verify`
transcript above showing `witness witnessed` and `log verify: sound`
(exit 0). A transcript that says `witness single-signature` is the
honest unwitnessed state and does not satisfy the acceptance.

### 6.2 Path B — the external C2SP witness cosignature (tebako#1295)

Prerequisites: the tamatebako log note key and each invited witness
org's cosigner note key are created in their own vaults on a trusted
machine — never in CI logs — and their vkeys are published out of band.

1. One-time key creation and pinning:

   ```console
   # tamatebako (log origin key; add --algorithm ml-dsa-44 for type 0x06):
   $ tebako registry log keygen --name <origin> --role log --out log.key
   # invited witness org (its own machine/vault):
   $ tebako registry log keygen --name <witness origin> --role cosigner \
         --algorithm ml-dsa-44 --out cosigner.key
   # every verifier pins both vkeys out of band:
   $ tebako registry log trust-note <log vkey>
   $ tebako registry log trust-note <witness vkey>
   ```

2. Operator publishes the signed checkpoint note for the current log:

   ```console
   $ tebako registry log note tpkg-registry.log --key-file log.key --out tpkg-registry.note
   checkpoint note for <origin>: size <n>, root <root> (tpkg-registry.note)
   ```

   Publish `tpkg-registry.log`, `tpkg-registry.note` and the log's vkey
   together.
3. The witness org cosigns on its own machine. First sight of an origin
   is TOFU (memory written to
   `$TEBAKO_HOME/note-witness/<sha256(origin)[:12]>.yaml`, backed up with
   the cosigner key):

   ```console
   $ tebako registry log cosign-note tpkg-registry.note --key-file cosigner.key \
       --tlog-key <log vkey> --out tpkg-registry.note
   checkpoint <origin> (size <n>, root <root>): cosigned by <witness origin> (<keyid>, ml-dsa-44) at <ts>
   ```

   Every later checkpoint from the remembered size `m` needs the proof
   from `m` to the new size `n`:

   ```console
   $ tebako registry log consistency-proof tpkg-registry.log --from <m> --to <n> --out proof.txt
   $ tebako registry log cosign-note tpkg-registry.note --key-file cosigner.key \
       --tlog-key <log vkey> --proof proof.txt --out tpkg-registry.note
   ```

   `cosign-note` refuses `STALE` (smaller size) and `SPLIT VIEW` (same
   size, different root) with exit 80, refuses a missing proof for a
   larger size with exit 64, and refuses a proof that does not rebuild
   the remembered old root or the new root with exit 80.
4. Publish the cosigned note. Every verifier runs:

   ```console
   $ tebako registry log verify-note tpkg-registry.note --log tpkg-registry.log \
       --require-cosignatures 1
   checkpoint <origin>: size <n>, root <root>
     log signature: valid (<origin>, keyid <keyid>, ed25519)
     cosignatures: 1 (<witness origin> (<keyid>, ml-dsa-44))
     the log matches the checkpoint
   ```

**Evidence for tebako#1295:** the published cosigned `tpkg-registry.note`
(URL and sha256), the published `tpkg-registry.log`, the log vkey and the
invited witness org's vkey with the out-of-band publication announcement,
the witness's previous checkpoint `(size, root)` and the consistency
proof file between that size and the note's size, the witness org's
confirmation that it cosigned on its own machine, and the `verify-note
--require-cosignatures 1` transcript above (exit 0). A note cosigned
only by a key generated by the log operator is a local test vector, not
this evidence.
