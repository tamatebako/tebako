# CNSA 2.0 / federal PQC guide

tebako ships a **CNSA 2.0 signing profile** (ML-DSA-87 over SHA-512), a
**PQC-only policy** (`--require-pqc-only`), and a **cryptography bill of
materials** (CycloneDX 1.6 CBOM) for the 2027 federal acquisition gate
(CNSSP 15 / NSA CNSA 2.0 FAQ; EO 14412 + OMB M-26-15 CBOM minimum
elements). The normative contract is spec 09 §5c (profile + policy),
spec 15 §8b (CBOM) and spec 45 (compliance bundle).

## What is different from the default (hybrid) line

| | hybrid (default, spec 09 §5b) | CNSA 2.0 profile (spec 09 §5c) |
|---|---|---|
| PQC arm | RFC 9980 `ML-DSA-65+Ed25519` (level 3) | RFC 9980 `ML-DSA-87+Ed448` (ML-DSA-87, level 5) |
| Arm sidecar | `<asset>.pqc.asc` | `<asset>.ml-dsa87.asc` |
| Signature digest | SHA-256 | **SHA-512** |
| Arm wire name / profile | `pqc` / `hybrid` | `ml-dsa87` / `cnsa2` |
| Classical arm | `<asset>.asc` (Ed25519) | `<asset>.asc` unless `--require-pqc-only` |

OpenPGP has no standalone ML-DSA algorithm: the RFC 9980 composite
`ML-DSA-87+Ed448` (code point 31) is the wire form of ML-DSA-87. Both
halves of the composite verify (RFC 9980 §5.3.3). The Ed448 half is the
composite's classical component; `--require-pqc-only` is the policy that
forbids the separate classical `.asc` arm.

## Signing

```text
# the hybrid line, unchanged (ML-DSA-65+Ed25519 arm at <asset>.pqc.asc)
tebako sign --key <keyid> <artifact...>

# the CNSA 2.0 line: <artifact>.ml-dsa87.asc (ML-DSA-87+Ed448, SHA-512)
# plus the classical <artifact>.asc when the key carries a classical arm
tebako sign --key <keyid> --pqc-profile cnsa2 <artifact...>

# PQC-only: no classical .asc is emitted; a lane that cannot produce a
# PQC arm is refused by name (spec 09 §5c)
tebako sign --key <keyid> --pqc-profile cnsa2 --require-pqc-only <artifact...>
TEBAKO_REQUIRE_PQC_ONLY=1 tebako sign --key <keyid> --pqc-profile cnsa2 <artifact...>
```

`--pqc-profile` accepts `hybrid` or `cnsa2`; anything else is a named
usage error (64). Requesting `cnsa2` with a key that carries no
ML-DSA-87+Ed448 signing subkey is a named refusal — the profile is
never silently downgraded to the hybrid arm or to classical-only.
`TEBAKO_REQUIRE_PQC_ONLY` is `1`/`true`/`yes` (on), `0`/`false`/`no` or
unset (off), anything else a named usage error.

## Keys: mint, rotate, cross-sign

The profile's signing key is any key carrying an **ML-DSA-87+Ed448
signing subkey**. Two operations in `tebako-signer::cnsa2` produce one:

- `generate_cnsa2_key(userid)` — a fresh **CNSA 2.0 key**: a v6
  ML-DSA-87+Ed448 primary (Certify + Sign usage) with no classical key
  material at all, so every signature the key makes is a level-5 PQC
  signature; the key is PQC-only by construction.
- `add_cnsa2_signing_subkey(secret_key, primary_fingerprint)` — grow the
  arm on an existing **v6** identity (the shipped dual-mode anchor,
  spec 09 §7). The primary fingerprint, the `pqc` pin and the embedded
  identity carry over unchanged (spec 09 §9's primary-vs-subkey rule);
  the existing classical Ed25519 arm and the hybrid
  ML-DSA-65+Ed25519 arm stay live. A v4 key is refused with the named
  `PqcVersionMismatch` (the v4 path is the fresh mint plus the successor
  statement, spec 09 §7).

Rotation from the shipped dual-arm keys (no big-bang cut-over):

1. **Grow the arm** on the running dual-mode anchor with
   `add_cnsa2_signing_subkey` (verifiers that trust the anchor
   automatically trust the new subkey binding).
2. **Publish under the profile**: `tebako sign --pqc-profile cnsa2` on
   release sidecars — the `.ml-dsa87.asc` arm rides beside the
   unchanged classical `.asc` (cross-signing: the classical arm keeps
   the line readable by every current toolchain).
3. **Move consumers** to the cnsa2 arm: `tebako-verify signature` files
   `.ml-dsa87.asc` as arm `ml-dsa87` (profile `cnsa2`) and reports the
   algorithm `ML-DSA-87+Ed448`; a consumer under
   `--require-pqc-only` / `TEBAKO_REQUIRE_PQC_ONLY=1` refuses an artifact
   whose only arm is classical (named state `pqc-only-refused`, finding
   `pqc-only-classical-refused`, exit 71).
4. **Stop the classical arm**: publish with `--require-pqc-only` — the
   `.asc` arm is no longer emitted and a lane without a PQC arm is
   refused by name.
5. **Retire** the predecessor's classical arm the same way as any root
   rotation (spec 09 §7: the successor statement and embedded roots).

## Verification

```text
tebako-verify signature --keyring <pubkey> <artifact> [<asc>...] [--require-pqc-only] [--json]
TEBAKO_REQUIRE_PQC_ONLY=1 tebako-verify signature --keyring <pubkey> <artifact>
```

Every arm a sidecar carries is classified by name, never silently:
`classical` (`.asc`), `pqc` (`.pqc.asc`, profile `hybrid`), `ml-dsa87`
(`.ml-dsa87.asc`, profile `cnsa2`). A trusted arm reports the algorithm
(`ML-DSA-87+Ed448` for the CNSA 2.0 arm), the issuer keyid and the
primary keyid. A well-formed signature whose algorithm the standalone
verifier does not implement is the named `unsupported` state (finding
`signature-algorithm-unsupported`, exit 71) — never `invalid`, never a
skip. Under `--require-pqc-only` an artifact with only a classical arm
is refused by name (exit 71); an artifact with a verified PQC-class arm
is accepted (any declared arm that is invalid or untrusted still fails).

The standalone verifier implements both halves of the composite:
ML-DSA-87 through `fips204` (FIPS 204) and Ed448 through
`ed448-goldilocks` + SHAKE256 (`tebako-verify::openpgp::ed448`), with
strict decoding (canonical points, torsion-free, S < L).

## CBOM

```text
tebako sbom <image.tfs | name[@version]> --crypto [--pqc-profile cnsa2] [--out cbom.cdx.json]
tebako sbom --runtime <env-image.tfs> --crypto --out cbom.cdx.json
tebako sbom --runtime-exe <exe> --crates <crate-inventory.json> --version <v> --crypto --out cbom.cdx.json
```

`--crypto` emits the **CycloneDX 1.6 CBOM** for the same subject the
SBOM describes: cryptographic-asset components (`cryptoProperties`)
enumerating the algorithms and protocols tebako's trust, image and
delivery path applies — the Ed25519 classical arm, the ML-DSA-65+Ed25519
hybrid arm, the CNSA 2.0 arm's ML-DSA-87 and Ed448, SHA-256 / SHA-384 /
SHA-512 / SHAKE256, BLAKE3 (limnifs drops), AES-256-GCM, HKDF-SHA256,
X25519 and TLS 1.3 — each with its occurrences and a
`tebako:quantum-safe` property. The document validates against
`docs/spec/schemas/cbom.schema.json`; it is deterministic
(content-derived serial, `SOURCE_DATE_EPOCH` timestamp).

The compliance bundle always carries the CBOM as `cbom.cdx.json`
(evidence role `cbom`, signed with the other evidence), so the CRA
technical-documentation pack (`tebako compliance cra`) and any
consumer of `tebako compliance bundle` receive it. `tebako compliance
verify` validates the CBOM's CycloneDX 1.6 structure when present.

## Gaps and notes

- The CNSA 2.0 **encryption** algorithm (ML-KEM-1024, RFC 9980 composite
  `ML-KEM-1024+X448`) is declared in the grammar (`CNSA2_ENC_ALGORITHM`)
  but the encrypted-image transform (spec 10) still wraps DEKs to
  OpenPGP recipients (X25519); ML-KEM recipient keys are the spec 10
  PQC-suite arc.
- The CNSA 2.0 signature profile does not yet have a registry pin
  field (`pqc_signature` pins the hybrid arm); a release that publishes
  the cnsa2 arm should pair it with the unchanged classical/PQC pins
  until the registry schema grows the arm.
- ML-DSA-87+Ed448 is a composite: the Ed448 component is not a CNSA 2.0
  algorithm; it is the RFC 9980 wire requirement for carrying ML-DSA-87.
