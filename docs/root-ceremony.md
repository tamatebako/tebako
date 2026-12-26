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
> Item 2 is realized as the **dual-mode anchor**: a FRESH v6 key whose
> certify-only Ed25519 primary carries both a classical Ed25519 signing
> subkey and the composite ML-DSA-65+Ed25519 signing subkey (RFC 9980) —
> one key identity, one fingerprint to pin, both modes. The composite
> algorithms exist only at v6 and RFC 9580 §10.1.1/§10.1.3 pin every
> subkey to its primary's version, so the executed v4 root cannot grow
> the arm (`add_pqc_signing_subkey` refuses v4 with
> `PqcVersionMismatch`). Item 3 (the classical→PQC successor statement)
> therefore STANDS: the executed root signs it at ceremony time to
> forward trust to the dual-mode anchor — the "successor exists before
> it is needed" property, delivered exactly as first planned. Item 5's
> ML-KEM half is the composite ML-KEM-768+X25519 encryption subkey on
> the dual-mode anchor. Machinery:
> `tebako_signer::pqc::generate_dual_mode_key` (the anchor mint) and
> `tebako_signer::pqc::add_pqc_signing_subkey` (the arm for an existing
> v6 identity), vendored rnp-rs 0.1.21 + `pqc` (the librnp v0.19.0-rc.1
> pin).
>
> **Transition record (2026-12-12).** The dual-mode anchor was MINTED:
> primary
> `35E2CD4C9786D6F6AD8A1C31C89A8F23E00AF6B48863E3C1F10D93409659298E`
> (v6, 64-hex), both arms proved Trusted at the mint; published at
> `/.well-known/tebako-key.asc`. It is the root in effect on every
> build whose librnp can read a v6 key. The 2026-09-09 v4 root is its
> PREDECESSOR there (verification only — spec 09 §2; archived at
> `/.well-known/tebako-key-2026-09-09.asc`) and the root in effect on
> the builds that cannot read a v6 key. Deviation: item 3's successor
> statement was not issued — the executed root's secret was not
> available — so the rotation ships as spec 09 §5b's dual-signature
> transition (the classical arm keeps the predecessor's instrument,
> the PQC arm is the anchor's) until every toolchain reads the anchor.
> Still open from the runbook: the ML-KEM
> encryption arm (item 5) and hardware-token storage; the mint ran on
> the owner's networked machine by the owner's decision, its record
> with the key store.
>
> **Keyless posture (tebako#1276, spec 09 §11; DESIGN LOCKED
> 2026-12-25).** The deviation "the CI signing-subkey export is
> unprotected" closes as a design: the CI signing instrument's target
> custody is the self-operated signing authority — a signing-enabled
> factory leg proves its GitHub Actions OIDC identity per request and
> receives the detached signature, so no long-lived private key lives in
> CI. The instrument is the `export_signing_instrument` cut (subkey
> secrets only; the primary stays public and the root stays on
> hardware), held in the authority's key store. The armored,
> passphrase-protected subkey export remains the documented fallback
> (break-glass, loud, never the default; its passphrase unlock is the
> prerequisite tracked with spec 09 §11.7). Consumer verification is
> unchanged: the signature is an ordinary OpenPGP signature from the
> same root-certified instrument. The closure is complete when the
> first live keyless factory leg's evidence lands (tebako#1276).

The ceremony produces, in order:

1. The **classical root** — Ed25519 OpenPGP keypair (the day-one
   anchor; executed 2026-09-09, v4).
2. The **dual-mode anchor** — a fresh v6 key: a certify-only Ed25519
   primary carrying a classical Ed25519 signing subkey AND the
   composite ML-DSA-65+Ed25519 signing subkey (RFC 9980), minted the
   same day: one primary identity, one fingerprint to pin, one trust
   record, both modes (the harvest-now-decrypt-later and Shor-class
   threats are countered by the quantum-resistant arm existing BEFORE
   it is needed). The composite algorithms exist only at v6, so the
   anchor is a new identity — the executed v4 root cannot grow the arm
   (RFC 9580 §10.1.1/§10.1.3 pin every subkey to its primary's
   version).
3. The **successor statement** classical root → dual-mode anchor
   (spec 09 §2's `TEBAKO-ROOT-SUCCESSOR-V1`), signed by the executed
   root at ceremony time — the trust-forwarding step for the
   classical→PQC transition, pre-made exactly so the successor exists
   before it is needed. The successor-statement machinery (spec 09
   §2/§8) stands unchanged for every future rotation as well.
4. **Per-key revocation certificates** (spec 09 §8 self-revocation
   format `TEBAKO-ROOT-REVOCATION-V1`) — pre-made for both keys.
5. The **encryption subkeys** (spec 10; encryption exists from day
   one, so an encrypted image made in year one never requires a key
   invented in year three): the executed X25519 arm on the classical
   root plus the composite ML-KEM-768+X25519 arm on the dual-mode
   anchor (the PQC encryption half).
6. The **public artifacts**: armored public keys + fingerprints, the
   successor statement, wired into `EMBEDDED_ROOT_FINGERPRINT` (the
   dual-mode anchor's 64-hex v6 fingerprint, with the executed root's
   40-hex fingerprint retained for the chain), published on
   tebako.org, and the CI secrets that let factories sign without the
   private keys ever leaving hardware.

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

## 3. Generate the root and the dual-mode anchor

Classical (Ed25519, day-one anchor — EXECUTED 2026-09-09, v4,
fingerprint `9E210CA8E9FDE9E6587740B2EFC3C250F7862A48`):

```
rnp --generate-key --userid "tamatebako root (classical) <root@tebako.org>" \
    --expert   # primary: eddsa/ed25519; NO encryption subkey here
```

The dual-mode anchor (a FRESH v6 key — certify-only Ed25519 primary +
classical Ed25519 signing subkey + the composite ML-DSA-65+Ed25519
signing subkey, RFC 9980; minted in one pass through the tebako-signer
machinery on the vendored rnp-rs stack, since the composite algorithms
exist only at v6 and a subkey always takes its primary's version):

```
# machinery: tebako_signer::pqc::generate_dual_mode_key
# — KeyBuilder::v6() mints the certify-only Ed25519 primary at v6;
#   SubkeyBuilder attaches the composite ML-DSA-65+ED25519 signing
#   subkey (the PQC arm) and the Ed25519 signing subkey (the classical
#   arm), each inheriting the primary's v6 version; re-exports the full
#   secret and public keys carrying both arms.
```

Record the executed root's 40-hex v4 fingerprint AND the dual-mode
anchor's 64-hex v6 fingerprint in the ceremony log, twice each, from
two independent read-backs (`rnp --list-keys --with-sigs` and an
armored export re-import on the second machine — the fingerprints must
agree across implementations of the read path, not just across
commands). Record the anchor's two arm fingerprints alongside: the pin
identity is the anchor's primary (spec 09 §9's primary-vs-subkey rule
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

Also pre-make the CI signing instrument's **subkey revocation**
(spec 09 §8/§11.5) and store it with the root revocations: with keyless
signing the instrument lives in the signing authority's key store
(§7 item 4 below), and a compromised instrument is then retired by the
same publishing exercise — publish the subkey revocation, destroy the
authority's key-store entry, and consumers reject the fingerprint
(`RevokedKey`, exit 72).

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
4. CI signing — the keyless posture (spec 09 §11, tebako#1276): the
   signing instrument is the `export_signing_instrument` cut of a
   **signing subkey** (NOT the root primary) — every subkey secret, the
   primary public. Its target custody is the self-operated signing
   authority: a signing-enabled factory leg proves its GitHub Actions
   OIDC identity per request and receives the detached signature, so no
   long-lived private key lives in CI. The armored,
   passphrase-protected export of the same instrument in org secrets
   remains the documented fallback (break-glass, loud, never the
   default). The root primary never leaves the tokens; compromise of the
   instrument costs a subkey revocation, not the root.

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
