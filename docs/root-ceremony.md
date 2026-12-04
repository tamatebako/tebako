# Tebako root key ceremony (roadmap 36)

The operational runbook for creating the tamatebako root of trust —
the expanded procedure behind spec 09 §7. Executed **once**, offline,
by the project owner, before signed releases ship. Everything here is
deliberate, rehearsed, and witnessed; nothing is improvised.

> **Execution record (2026-09-09).** The ceremony was executed in
> classical-only form: the Ed25519 root
> `9E210CA8E9FDE9E6587740B2EFC3C250F7862A48` exists offline with an
> X25519 encryption subkey, the tool-generated self-revocation
> certificate is pre-made, the sign/verify drill passed, and the CI
> signing subkey is wired into the org secrets. Items 2 (the PQC root),
> 3 (the successor statement), and the ML-KEM half of 5 below remain
> PLANNED — they wait on the tebako-crypto toolkit's ML-DSA/ML-KEM line
> (roadmap 72). Hardware-token storage also remains the target; the
> executed ceremony used software storage on the ceremony machine. The
> full deviation record lives with the offline key store.
>
> **Dual-mode realization (tebako#1186, this runbook's updated form).**
> Item 2 is now realized as the **PQC signing arm**: a composite
> ML-DSA-65+Ed25519 signing subkey added to the classical root per RFC
> 9980 — the anchor becomes dual-mode under one key identity instead of
> across two identities. Item 3 (the classical→PQC successor statement)
> is retired: the "successor exists before it is needed" property is
> delivered intra-key by the composite arm; the successor-statement
> machinery (spec 09 §2/§8) stays for future rotations. Item 5's ML-KEM
> half is realized as the composite ML-KEM-768+X25519 encryption subkey
> alongside the executed X25519 one. Machinery:
> `tebako_signer::pqc::add_pqc_signing_subkey` (vendored rnp-rs 0.1.18 +
> `pqc`, RFC 9980 composite keygen against the existing primary); the
> ceremony execution is the owner's offline act, PLANNED.

The ceremony produces, in order:

1. The **classical root** — Ed25519 OpenPGP keypair (the day-one anchor).
2. The **PQC signing arm** — a composite ML-DSA-65+Ed25519 signing
   subkey on the classical root (RFC 9980), added the same day, making
   the anchor dual-mode: one primary identity, one fingerprint to pin,
   one trust record, both modes (the harvest-now-decrypt-later and
   Shor-class threats are countered by the quantum-resistant arm existing
   BEFORE it is needed).
3. ~~The **successor statement** classical → PQC~~ — RETIRED by item 2's
   dual-mode realization (the succession property is intra-key now); the
   successor-statement format and machinery (spec 09 §2/§8) stand
   unchanged for any future anchor rotation.
4. **Per-key revocation certificates** (spec 09 §8 self-revocation
   format `TEBAKO-ROOT-REVOCATION-V1`) — pre-made for the root.
5. The **encryption subkeys** on the classical root (spec 10; encryption
   exists from day one, so an encrypted image made in year one never
   requires a key invented in year three): the executed X25519 arm plus
   the composite ML-KEM-768+X25519 arm (the PQC encryption half).
6. The **public artifacts**: armored public keys + fingerprints, wired
   into `EMBEDDED_ROOT_FINGERPRINT`, published on tebako.org, and the
   CI secrets that let factories sign without the private keys ever
   leaving hardware.

Terminology: rnp (via the tebako-crypto toolkit, full botan with PQC)
is the ONE signature mechanism (spec 09 §2). All commands below are
illustrative rnp CLI invocations; the toolkit payload is the supported
environment for running them.

## 1. Participants and environment

- **Owner** (executes), **witness** (observes and countersigns the
  ceremony log — one trusted person minimum).
- An **air-gapped machine**: freshly booted from trusted read-only
  media, network interfaces disabled or physically absent, no
  persistence. Work in a ramdisk/tmpfs; nothing touches disk.
- **Two hardware tokens** minimum (classical root lives on one, PQC
  root on the other — different vendors preferred, so a firmware
  compromise cannot take both).
- **Two offline backup media** (encrypted USB or printed armored
  exports in tamper-evident storage), stored in physically separate
  locations.
- The ceremony log: paper. Every step, every fingerprint, every
  command outcome is written down and countersigned by the witness.

## 2. Pre-flight checklist

- [ ] tebako-crypto toolkit payload fetched in advance and its sha256
      verified against the release index on a SECOND machine (the
      toolkit itself must be authentic before it may mint the root).
- [ ] Toolkit + verified checksum transferred to the air-gap via
      read-only media.
- [ ] ramdisk workspace: `mkdir /tmp/ceremony && cd /tmp/ceremony`
      (tmpfs, never swap-backed).
- [ ] `umask 077`; confirm no network: any lookup must fail.
- [ ] Entropy sanity: generate a throwaway key, inspect it, discard.

## 3. Generate the root and its PQC arm

Classical (Ed25519, day-one anchor):

```
rnp --generate-key --userid "tamatebako root (classical) <root@tebako.org>" \
    --expert   # primary: eddsa/ed25519; NO encryption subkey here
```

PQC signing arm (the dual-mode realization — a composite signing subkey
ON the classical root, RFC 9980; executed through the tebako-signer
machinery on the vendored rnp-rs stack, since the composite algorithm
must be added against the existing primary):

```
# machinery: tebako_signer::pqc::add_pqc_signing_subkey
# — SubkeyBuilder over rnp_op_generate_subkey_create with algorithm
#   "ML-DSA-65+ED25519" and usage Sign, executed against the loaded
#   root's primary handle; re-exports the full secret key carrying the
#   new subkey.
```

Record the root's 40-hex fingerprint in the ceremony log, twice, from
two independent read-backs (`rnp --list-keys --with-sigs` and an
armored export re-import on the second machine — the fingerprints must
agree across implementations of the read path, not just across
commands). Record the new subkey's fingerprint alongside: the pin
identity stays the root's primary (spec 09 §9's primary-vs-subkey rule
covers both arms).

## 4. The encryption subkeys (day one)

```
rnp --edit-key <classical-fp>   # add subkey: mlkem768/x25519 composite
# (alongside the executed X25519 encryption subkey)
```

spec 10's encrypted images require a recipient key that exists from the
start. Adding the PQC arm later would split history into pre/post eras;
adding it now costs nothing.

## 5. Pre-make the revocations

Self-revocations (spec 09 §8 format `TEBAKO-ROOT-REVOCATION-V1`,
`reason: compromise`), signed by the root itself.

The classical→PQC successor statement is RETIRED (the dual-mode
realization made the classical→PQC succession intra-key; the
successor-statement format and machinery stand unchanged for any future
anchor rotation — should a future root R2 ever replace this anchor,
the statement is drafted then, from this anchor).

Store the revocations with the private key. Publish them NOT. They
exist so that the worst day (key compromise) is a publishing exercise
executed calmly, not a drafting exercise executed under attack.

## 6. Move the keys to hardware; make the backups

- Classical private key → hardware token A; PQC private key → token B.
- Armored exports (private, passphrase-protected) → backup media ×2,
  geographically separated.
- After transfer: secure-delete the ramdisk copies, power off the
  air-gap (tmpfs dies with it), witness countersigns the log.

The private keys now exist ONLY on the tokens and the two backups.
The passphrases exist ONLY in the owner's head and one sealed physical
envelope.

## 7. Wire the public half (online machine)

1. `crates/tebako-bootstrap/src/lib.rs`:
   `EMBEDDED_ROOT_FINGERPRINT = "<CLASSICAL-FP>"` (the constant is
   empty until this moment — empty means dev/unsigned-first mode).
2. tebako.org: publish both fingerprints, the classical armored public
   key, and the policy text ("releases verify against the classical
   root; the PQC root is the announced successor class").
3. GitHub org `.github` repo + keyservers: the armored public key
   (fingerprint-addressed distribution, spec 09 §9 channel 3).
4. CI secrets: armored, passphrase-protected export of a **signing
   subkey** (NOT the root primary) — factories sign releases with the
   subkey; the root primary never leaves the tokens. Compromise of CI
   then costs a subkey revocation, not the root.

## 8. Rehearse (before the first signed release)

On a test machine with `TEBAKO_TRUSTED_ROOT` pointing at a scratch
keyring:

- [ ] Sign a scratch artifact with the subkey; verify it resolves to
      the embedded root (the chain path, spec 09 §4).
- [ ] Publish the pre-made PQC successor statement into the successors
      dir of the scratch keyring; confirm trust forwards
      (TOFU-register, audit journal entry).
- [ ] Publish a pre-made revocation; confirm the revoked fingerprint
      is rejected (`RevokedKey`, exit 72) even on previously-valid
      artifacts.
- [ ] Restore the scratch keyring; log the drill in the ceremony log.

Revocation/rotation must be muscle memory BEFORE they are needed —
spec 09 §8 makes this drill part of the ceremony, not an appendix.

## 9. What never leaves the room

Root private keys (token-bound), the passphrases, the unpublished
successor statement, the unpublished revocations, the ceremony log's
private-key sections. The fingerprints and public keys are the ONLY
ceremony outputs that are public — everything else is a secret whose
exposure is itself the incident the revocations exist for.
