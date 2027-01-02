# Spec 09 — Trust and signing (authentication)

Normative specification of integrity and authenticity for every binary
part: bootstrap, runtime payloads, data payloads, and release indexes.
Status: signing machinery SHIPPED (M29 phase 2); the classical root key
ceremony EXECUTED 2026-09-09 (§7); release signing SHIPPED — each
platform leg's publish invocation signs its own released parts and index
shards behind
`TEBAKO_RELEASE_SIGNING_ENABLED` (§6; the finalize-pass sign step was
retired by spec 13 §2a's de-rendezvous, 2026-09-12). Runtime FETCH-TIME verification
(§4's resolve-path point, §5's signed index forms, spec 13 §2a's
per-artifact `signature`) is SHIPPED in the CLI's press-time resolver
and the shim's dispatch-time fetch (roadmap 80/G1, tebako#567's chain);
the bootstrap's first-run runtime download is the remaining leg
(PLANNED — until it lands, the bootstrap verifies sha256 only and never
reads `signature` declarations: the pre-G1 behavior, landing together
with the `openpgp-verify` capability flip of the rollout note below).
Payload verification (§4's install-time point, extended 2026-09-13 to
the press-time compose-closure and spawn-walk payload fetches) is
SHIPPED; the store-side anchor stays the `.sha256` sidecar. Keyless
(OIDC-backed) CI signing (§11, tebako#1276) is DESIGN-LOCKED: the
exchange grammar and its verification are SHIPPED in
`tebako-signer::keyless`, the client verb `tebako-pkg sign --keyless`
and its exchange client (`tebako-signer::keyless_client`) are SHIPPED
(tebako#1381), and the §11.7 passphrase-protected key unlock is SHIPPED
(`tebako-signer` `KeyPassphrase`, `sign_detached_with_passphrase`); the
signing authority service and the first live keyless factory leg are
PLANNED.

> **Rollout phase — unverified-first (roadmap 72).** The shipped
> tebako-bootstrap is built WITHOUT OpenPGP verification (the
> `openpgp-verify` cargo feature is off): signed packages execute with a
> loud UNVERIFIED warning + audit journal, unsigned packages with the
> legacy warning; `TEBAKO_REQUIRE_SIGNED=1` fails closed (exit 71)
> because a strict-mode request must never silently downgrade.
> OpenPGP verification returns via the crypto toolkit payload
> (`tebako-crypto`, rnp+botan full+PQC, fetched on demand and
> Ed25519-verified by the bootstrap) — this spec is the TARGET model;
> the phase-1 deltas live in spec 06 §3.

## 1. Threat model

Parts travel over mirrors/CDN and are shared between machines. HTTPS +
sha256 against a same-channel manifest protects the TRANSPORT, not the
OBJECT: whoever swaps the artifact swaps the manifest too. The tpkg
crc32 is integrity-vs-accident only — documented as non-authentic
(spec 02 §2). For the relationship to the OS-level trust gates
(Gatekeeper, Authenticode) — who validates the bootstrap versus what
tebako validates below it — see spec 12 §5.

## 2. The chain of trust

1. **Root of trust:** the tamatebako release signing keypair (OpenPGP via
   rnp-rs — the ONE signature mechanism for trailers, manifests, and
   release indexes alike: one keyring, one verify path). Root fingerprint
   published on tebako.org AND embedded in the loader/CLI at release time
   (`EMBEDDED_ROOT_FINGERPRINT`; dev override `TEBAKO_TRUSTED_ROOT`). The
   fingerprint grammar is version-keyed (RFC 4880 §12.2 / RFC 9580
   §5.5.4): 40 hex for a v4 key, 64 hex for a v6 key — every fingerprint
   input in the toolchain (registry `signing.fingerprint`,
   `--expect-fingerprint`, `tebako keys remove`) accepts both. The
   CLI additionally embeds the root PUBLIC KEY
   (`tebako_signer::ROOT_PUBLIC_KEY`, byte-identical with
   `https://www.tebako.org/.well-known/tebako-key.asc`), so first-party
   signature verification needs no key distribution at all (§9's
   zero-interaction rule); the size-gated bootstrap stays
   fingerprint-only, the public key reaching its keyrings through the
   normal channels. **The root in effect is PROBED, never assumed.** A
   build's librnp may lack the v6 packet format (a classical-flavor
   build cannot parse a v6 key at all, and one unreadable packet fails
   a whole keyring's load), so the root in effect is the v6 anchor
   where the build's librnp can read it and the classical root where it
   cannot (`tebako_signer::root_fingerprint`, decided by a one-time
   load probe). **Predecessor roots**
   (`tebako_signer::predecessor_roots`;
   `EMBEDDED_PREDECESSOR_ROOT_FINGERPRINTS` in the bootstrap — the
   parity test asserts the two records agree) are the roots the current
   one superseded — `(fingerprint, armored public key)` — trusted for
   VERIFICATION wherever the superseding root is in effect: their
   public keys ride the embedded keyring, so an artifact published
   under the root of its day verifies after a rotation. A predecessor
   never starts a successor chain and is not removable (`tebako keys
   remove` refuses it like the current root). The list is empty where
   the classical root is still the current one.
2. **Production (releases):** every released part (runtime payloads,
   bootstrap, src tarballs, libraries) ships a detached `.asc` per
   artifact PLUS a signed release manifest — one verify path for all.
   **The anchor is dual-mode (tebako#1186, RFC 9980):** the same primary
   identity carries a classical signing arm (the Ed25519 signing subkey —
   the pre-PQC mode) and a PQC signing arm (the composite
   ML-DSA-65+Ed25519 signing subkey of RFC 9980 — the PQC mode). The two
   arms are two signing instruments under ONE primary, so registry pins
   and `signature.keyid` / `pqc_signature.keyid` name the same PRIMARY
   keyid for both (§9's primary-vs-subkey rule covers both arms). A
   composite signature carries both components (ML-DSA AND Ed25519) and
   is valid only when both verify — the PQC mode therefore authenticates
   without depending on classical hardness: an artifact authenticated
   under the PQC arm stays authentic even under a classical break that
   would invalidate the Ed25519 arm. A release line MAY ship both arms
   per artifact (§5b's hybrid form); pre-hybrid lines ship the classical
   arm only and verify exactly as before (keep-forever, spec 13 §8).
3. **Packages:** the tpkg v2 extension (spec 02 §4) carries per-slot
   SHA-256 + signer keyid + the OpenPGP signature over the canonical
   trailer bytes.
4. **Rotation:** a signed successor-key statement
   (`TEBAKO-ROOT-SUCCESSOR-V1` — canonical lines binding predecessor →
   successor fingerprint, detached signature from the predecessor) lets
   any machine forward trust with no out-of-band step: the loader applies
   the statement chain from a trusted root and TOFU-registers the
   successor. Machine-readable grammar:
   `docs/spec/schemas/successor-statement.yaml`. Revocation procedure
   documented and rehearsed.

## 3. Opt-in rules (locked)

- Signing is **per-package opt-in**: `tebako-pkg bundle --sign[=keyid]`.
  Without it the package is plain v1, byte-identical to pre-signing — no
  key, no prompt, no ceremony. A press-local key is generated and cached
  under `$TEBAKO_HOME/keys` only on the first explicit `--sign`.
- Rewrite operations (insert-image/remove-image/set-runtime/reassemble)
  preserve the input's signing state.
- **Only the presence of a signature is optional — verification of signed
  packages is always strict** (exits 71/72, spec 06 §4).
- **v1-legacy rule:** unsigned v1 packages exist in the wild and stay
  runnable — accepted as LEGACY with a loud stderr warning **on first
  acceptance per machine** (marker
  `$TEBAKO_HOME/warned-legacy/<sha256(path|size|mtime)>`; a re-pressed or
  replaced binary warns again) plus an audit-journal entry on **every**
  acceptance (tebako#400: the per-run repetition was unactionable noise;
  the durable remedy is `tebako press --sign` — v2-signed trailers never
  warn). A package whose developer declared `quiet_notices` (spec 23
  §14) carries `TPKG_FLAG_QUIET_NOTICES` (bit 3) and suppresses this
  warning and the spec 06 §5 progress lines on every run — the bit
  rides inside the signed region, so it cannot be forged onto a signed
  package, and the journal entry is written regardless.
  `TEBAKO_REQUIRE_SIGNED=1` is the explicit opt-in
  hard-fail for hardened environments — never the default; it is
  checked FIRST and outranks the quiet bit.
- **Fail closed everywhere:** no insecure-skip flag.
- Encryption is likewise per-image opt-in (spec 10).

## 4. Verification points

- **Press time:** the CLI verifies release signatures before using any
  part (fail closed). Trusted keyring in `$TEBAKO_HOME`; our root key
  embedded (the fingerprint in the loader, the full public key in the
  CLI); additional keys TOFU-registered with a named prompt. The point
  covers every part a press CONSUMES: the runtime pair (the runtime-fetch
  point's press leg, above) and every registry payload the compose
  closure (spec 23 §13) or the spawn walk (spec 23 §13.6, spec 32 §6)
  fetches — a declared `signature` verifies BEFORE the bytes enter the
  payload cache and before the press pins their digest into the lock, so
  a tampered slice can never be laundered into a lock pin that downstream
  installs and runs then trust. The matrix is the install-time point's,
  unchanged: signed verifies strict (71 invalid / 72 untrusted / 72
  signer-key-changed); unsigned warns loud + journals
  (`event=legacy-unsigned-accepted`) and fails closed (71) under
  `TEBAKO_REQUIRE_SIGNED=1`; a cache hit stands on its trust anchor
  (spec 05 §4 — verified when the bytes entered, never re-verified per
  use). This is spec 23 §13.4's trust uniformity made literal: carried
  and shared slices pass the same gate at the same moment.
- **Install time:** registry-pinned payload signatures verify against the
  trusted keyring PLUS the embedded root public key — a tamatebako-signed
  payload verifies Trusted on a fresh machine, no registration step.
- **Runtime fetch (resolve time — the per-binary fetch paths: the
  shim's dispatch-time download and the CLI's press-time resolver SHIPPED
  (roadmap 80/G1); the bootstrap's runtime download is the remaining
  leg, PLANNED):** the resolver
  verifies the consumed index form's detached signature (§5) BEFORE
  trusting its digests, then verifies each fetched artifact whose entry
  declares `signature` (spec 13 §2a) — always strict: an invalid
  signature → exit 71; a signer keyid whose primary is not in the
  trusted keyring → exit 72; a declared `.asc` that does not fetch →
  exit 71 (a signing declaration without its signature asset is an
  invalid signing state, never a skip). The sha256 check then runs as
  today (exit 70). An entry with NO signature anywhere (a pre-signing
  release line — those releases are keep-forever, spec 13 §8) is
  accepted with a loud stderr warning + audit journal
  (`event=unsigned-runtime-fetch`) on every fetch — the download moment
  IS the trust decision here (§9's two-models rule) — and refused with
  exit 71 under `TEBAKO_REQUIRE_SIGNED=1`. A bootstrap built without
  `openpgp-verify` treats declared runtime signatures exactly as it
  treats signed trailers (spec 06 §3): loud UNVERIFIED warning +
  journal, sha256 enforced as integrity-only, exit 71 under
  `TEBAKO_REQUIRE_SIGNED=1` naming the missing capability. The store
  markers keep their spec 05 §4 semantics — verification happens at
  fetch/install, never per run.
- **First run:** the loader verifies the trailer signature against the
  keyring, then each slot's sha256 before mounting/extracting (streaming,
  one pass at install time; the trust-anchor marker avoids re-hashing
  every run — spec 05 §4).
- **Runtime driver:** re-verifies an image's sha256 against the trailer
  before mount (integrity; authenticity already established by the
  trailer signature).

## 5. Release index authentication

Every index form a resolver can consume ships a detached `.asc` from the
factory's release key, and the resolver verifies the signature of the
form it consumed BEFORE trusting its hashes — closing the gap where a
MITM swaps both package and unsigned manifest. Same keyring, same verify
path. Per runtime factory release (spec 13 §2a): each per-package shard
`<stem>.manifest.json` ships `<stem>.manifest.json.asc` (the sidecar-era
authority is signed first), every per-asset `<asset>.sha256` sidecar
ships `<asset>.sha256.asc`, and every payload asset
(the interpreter exe, the env image, a windows dll) ships its own
`<asset>.asc`. **No artifact is ever "covered by" another artifact's
signature** (2026-09-12, roadmap 85): every served name carries its own
`.asc` on signing-enabled lines, signed by the invocation holding the
fresh bytes. **Bundle-era lines (additive, 2026-09-24, spec 36) keep the
rule exactly**: the served names are the bundle, its sidecar, and the
shard — three `.asc`s per leg — and the bundle's MEMBERS are not served
names; their authenticity flows from the signed shard's per-member pins
verified post-unpack (spec 36 §4), never from an assumption about the
container. The monoliths are never release assets (spec 13 §2a's
de-rendezvous), so no `manifest.json.asc` / `SHA256SUMS.txt.asc` exist
on a release; a consumer-side derived index verifies by re-derivation
from the signed shards.

**Product releases (tebako#1323) follow the same rule.** Every published
object — binaries, preload shims, link-unit tarballs, CycloneDX SBOMs,
installer containers — ships its own `<asset>.sha256` sidecar, and each
asset AND each sidecar carries its own signature arms (`<name>.asc`,
plus `<name>.pqc.asc` on a PQC-armed line). `SHA256SUMS` and
`manifest.json` are never product release assets: the release index IS
the published asset set plus the signed sidecars. Pre-1323 product
releases carrying a monolith remain installable (invariant 7) — a
consumer reads the sidecar first and falls back to `SHA256SUMS` only
when no sidecar is served. The entry's `signature: {keyid, asc}` fields name the
per-artifact sidecars — the same SSOT rule as `filename`: the factory
declares the spellings, consumers flow them verbatim and never
synthesize. `keyid` names the signer's PRIMARY keyid (§9's
primary-vs-subkey rule). All of it is additive: pre-signing releases
carry none of it and stay installable under §4's unsigned-fetch rule
(keep-forever, spec 13 §8); a release that declares a `signature` for an
artifact MUST ship that `.asc` — a declaration without its signature
asset is an invalid signing state (§4: exit 71 at fetch, and the
factory's publish fails before that, spec 13 §2a).

**Advisory evidence is not a trust gate (spec 04 §2, registry MINOR 12;
tebako#1273).** A registry/index head may carry the additive, schema-
versioned `advisories:` block naming matched vendored-dependency CVEs and
their status (`open` / `fixed-in-pin` / `not-applicable` /
`under-investigation`) with the pin,
severity and remediation. It is machine-visible evidence produced by the
vendored-crypto CVE monitor (`tebako-advisory`, docs/vulnerability-
process.md §6). It never gates resolution or verification — an open
advisory changes nothing about which row resolves, installs, or verifies;
consumers that predate the block ignore it.

**Signed status declarations (spec 04 §2, registry MINOR 13;
tebako#1353).** A row's yank/quarantine state (`status: yanked` /
`status: quarantined`) is a trust-bearing statement when the registry is
signed: a registry carrying a head `signing:` block (the §9.1 key the
config book pins at `tebako add-registry`) MUST sign every such row with
`status_signature: {keyid, sig}` — the detached OpenPGP signature by the
head key over the canonical payload `tebako-registry-status-1` (one
tagged line per field: payload, version, status, reason, advisories,
replacement, effective; spec 04 §2 owns the byte-exact shape). `keyid`
names the signing key's primary keyid (§9's primary-vs-subkey rule);
`sig` is inline — hex-encoded binary OpenPGP packets (the spec 41 §4
head-record spelling) or an armored PGP SIGNATURE block. Verification is
the existing registry-trust machinery, fail closed and never per-run:
the document's `signing.fingerprint` must equal the book's pinned
fingerprint (`RegistryKeyMismatch`, exit 72), the signature must verify
against the head key (`StatusSignatureInvalid`, exit 71), and its issuer
must resolve to the pinned primary (`StatusSignatureUntrusted`, exit 72).
An unsigned yanked/quarantined row on a signed registry is
`UnsignedStatusRow` (exit 70 — the status-row form of the signed-row
policy). The checks run at `tebako add-registry`, `tebako registry
validate`, the CLI's install/compose/spawn registry walk, and the shim's
dispatch-time registry reads. Pre-MINOR-13 `status: withdrawn`
tombstones stay readable without a signature (a signed one is accepted
and verified when present). The same status declaration is the source
of the registry-status advisory entries and VEX document
(`tebako-advisory`, spec 04 §2's VEX coupling); a status row's
advisory ids ride as evidence, never as a second trust root.

## 5a. The runtime pair's chain of trust — the runtime-root rule (tebako#1165)

A stitched package's integrity rides the container: the v2 signing
extension's per-slot digests sit inside the signed region (spec 02 §4),
so the trailer's signature covers every mounted byte. **The runtime pair
has no container.** The interpreter exe and the env image are two bare
release artifacts; no trailer spans them, and the env image — the bytes
the driver mounts whole at the runtime root (spec 17) — is not "inside"
anything signed. The runtime root's integrity story is therefore its own
rule, stated once here:

1. **Nothing is covered by another artifact's signature.** The exe and
   the env image each ship their own `<asset>.asc` (§5's standing rule)
   and each digest is pinned by the release's SIGNED index (the
   per-package shard, spec 13 §2a). The binding of the PAIR is the
   shared shard: one signature over one manifest that pins both digests.
   The env image never inherits authenticity from the exe — an
   inheritance rule would let a substituted image pass under a genuine
   exe, which is precisely the substitution this section exists to
   refuse.
2. **The trust decision happens at fetch, per facet, by name.** The
   resolver verifies the consumed index form's signature first (§5),
   then each facet's declared `.asc` over its own bytes (invalid → exit
   71; untrusted signer → 72), then the facet's sha256 against the
   verified index's pin (exit 70) — BEFORE the bytes enter the store
   (§4). The env image passes the same gate as the exe; a tampered image
   fails with the image's name in the refusal, never as a mount-time
   surprise.
3. **The store marker is the trust anchor.** A verified install writes
   the image read-only beside `<image>.sha256` + `<image>.origin`
   markers (spec 05 §4). The anchor records that the bytes it names were
   verified when they entered; a run never re-verifies (spec 05 §4's
   standing rule — verification at fetch/install, never per run).
4. **The run mounts on the anchor's authority.** The driver mounts
   `TEBAKO_RUNTIME_IMAGE` whole-file at the runtime root without
   re-hashing it: the mounted tree's bytes are exactly the bytes the
   signed release pinned, because the store admitted nothing else. The
   runtime root's integrity IS the image's integrity, and the image's
   integrity chains: signed shard → per-asset signature → pinned digest
   → store anchor → mounted root.
5. **Re-verification is an explicit verb, not a per-run tax.**
   `tebako doctor` re-binds every cached runtime facet's bytes to its
   anchor on demand — a tampered env image is a named
   `sha256 MISMATCH` problem identifying the file, and a cache entry
   whose anchor no longer matches is re-fetched or refused, never
   mounted on faith.

Unsigned runtime lines stay installable under §4's unsigned-fetch rule
(loud warning + journal, `TEBAKO_REQUIRE_SIGNED=1` refuses) — the chain
above is the SIGNED line's contract, and the unsigned line's honesty
about what it is.

## 5b. Hybrid signing — the dual-arm wire form (tebako#1186/#1187)

The anchor is dual-mode (§2). A signed release line MAY authenticate
each artifact under both arms. The wire form is additive — pre-hybrid
releases carry none of it and verify exactly as before; readers without
PQC capability never request the PQC names, so their behavior is
unchanged by construction (spec 00 invariant 7).

- **Naming (SSOT; consumers flow the spellings verbatim, never
  synthesize):**
  - `<asset>.asc` — the CLASSICAL arm: the existing detached signature,
    unchanged in coverage and meaning. The signer has ONE arm rule,
    owned by `tebako_signer::sign_detached` (so every signing path —
    artifacts, trailers, release indexes, registry logs — gets it): a
    PRIMARY fingerprint resolves to the key's classical signing arm —
    the Ed25519 subkey of a dual-mode key, or the one arm of a CI
    instrument whose primary is public — and a signing primary is its
    own classical arm. An artifact signature therefore never issues
    from a certify-only primary, and never from an implementation's
    choice among several signing subkeys. The explicit-key form
    (`sign_detached_as`) is the ceremony's alone: a successor statement
    is the root primary's signature.
  - `<asset>.pqc.asc` — the PQC arm: a detached signature from the
    anchor's composite ML-DSA-65+Ed25519 signing subkey (RFC 9980) over
    the same bytes as `<asset>.asc`. Additive; a release that declares
    it MUST ship it — the §5 invalid-signing-state rule applies per
    arm.
  - Sidecars follow the same rule: `<stem>.manifest.json.pqc.asc`,
    `<asset>.sha256.pqc.asc`.
  - The shard's `signature:` block gains the additive optional key
    `pqc_signature: {keyid, asc}`. Pre-hybrid releases carry none of
    it; consumers that do not understand the key ignore it (additive
    schema rule, spec 03). `keyid` names the signer's PRIMARY keyid
    exactly as `signature.keyid` does — the issuer subkey is never the
    pinned identity (§9). The two pins name ONE key, except in the
    dual-signature transition below, where each names its own key's
    primary.
- **The dual-signature transition.** A rotation across toolchains
  that cannot all read the new root ships TWO signatures from TWO keys
  rather than moving trust by a tool release: the classical `.asc`
  keeps issuing from the key every toolchain reads (the predecessor
  root's instrument), and `.pqc.asc` issues from the new anchor's
  composite arm. Each arm verifies against its own embedded root; each
  registry pin names its own key's PRIMARY — `signature.keyid` the
  classical key's, `pqc_signature.keyid` the anchor's; a build without
  the PQC capability reports the declared arm as the capability-missing
  class; and no tool released before the transition fails on an
  artifact published after it. The second key is `--pqc-sign=<keyid>`
  on publish and `--pqc-key <keyid>` / `--pqc-key-file <path>` on
  sign; a build that cannot serve the arm publishes classical-only and
  says so. The transition ends when every toolchain reads the anchor:
  the `.asc` moves to the anchor's classical arm (the second key
  retires — one dual-mode key signs both), the predecessor stops
  signing and stays trusted for verification.
- **The declared-arms rule (fail closed).** Every arm a shard DECLARES
  is verified: a declared arm whose `.asc` / `.pqc.asc` asset does not
  fetch, or whose signature does not validate, is an invalid signing
  state — exit 71 naming the arm — never a skip and never a silent
  downgrade to the other arm. An artifact is authenticated IN A MODE
  iff that mode's arm verifies; both arms declared ⇒ both must verify
  (strict consistency — a forged or tampered arm is a loud failure, not
  a quiet fallback). At least one declared arm must exist and verify
  for the artifact to enter the store under the signed line. Unsigned
  artifacts follow §4's unsigned rules unchanged;
  `TEBAKO_REQUIRE_SIGNED=1` keeps its semantics (fails closed on
  unsigned; an unsigned artifact never gains arms).
- **Delta carriers are both-arms-mandatory (spec 50 §2, spec 55 §4).**
  The offline update carriers sign their own manifests under BOTH arms
  by rule, not by opt-in: the bundle delta's `DELTA.yaml` and the image
  delta's `IMAGE-DELTA.yaml` each declare `signer: {keyid, pqc_keyid}`
  and `signatures.arms` (classical + PQC over the manifest bytes), a
  missing arm is a named refusal (71), and a classical-only key cannot
  emit either carrier (71 at sign time). Both verifiers run through the
  one verifier (`bundle::verify_manifest_arms`: keyids equal to the
  recorded signer, files present, arms verified against the trusted
  keyring), so a forged or tampered carrier fails closed with the
  target untouched. The declared-arms rule above is the same rule
  viewed from the artifact side.
- **Trailer signatures (spec 02 §4) stay classical-only.** The v2
  signing extension's single embedded signature is the classical arm;
  the package's PQC arm rides the detached sidecar `<package>.pqc.asc`
  over the same canonical bytes (`slot table ‖ ext blocks ‖ digests ‖
  keyid ‖ header`). Consequence: the size-gated bootstrap — with or
  without `openpgp-verify` — needs no PQC capability at all; its
  UNVERIFIED class and exit codes are unchanged, and a hybrid-signed
  package runs on a pre-hybrid bootstrap exactly as a classically
  signed one does.
- **Capability negotiation (fail closed, named).** A consumer built
  with tebako-signer's `pqc` cargo feature compiled OUT treats a
  declared PQC arm as the UNVERIFIED class: loud warning + audit
  journal, the sha256 trust anchor enforced as integrity-only, and exit
  71 under `TEBAKO_REQUIRE_SIGNED=1` naming the missing capability —
  the same rollout posture as spec 06 §3's `openpgp-verify` rollout for
  classical signatures. A consumer whose librnp lacks `ENABLE_PQC`
  (runtime probe `tebako_signer::pqc::supports_pqc`) behaves the same;
  the probe's false answer is never a silent downgrade — PQC operations
  are the named `PqcUnsupported` error, and a built-without-`pqc`
  caller gets the named `PqcCompiledOut` error (spec 14's
  optional-capability rule).

## 5c. The CNSA 2.0 / federal PQC profile and the PQC-only policy (tebako#1425)

**Status: SHIPPED** (`tebako sign --pqc-profile cnsa2`, the
`--require-pqc-only` / `TEBAKO_REQUIRE_PQC_ONLY=1` policy, the
ML-DSA-87+Ed448 arm verified by both engines). Owner of the profile
grammar: `tpkg::pqc_profile` (profile names, arm suffixes, the policy
env var — one owner, spec 00 invariant 10). Signer machinery:
`tebako-signer::cnsa2`; the signing lane: `tebako-pkg::sign`; the
standalone verifier: `tebako-verify::signature` + the pure-Rust
`openpgp` engine; the guide: `docs/cnsa2-federal-pqc.md`.

From 1 January 2027 new National Security System acquisitions must be
CNSA 2.0 compliant (CNSSP 15 / NSA CNSA 2.0 FAQ): ML-DSA-87 (FIPS 204,
level 5) for signatures, ML-KEM-1024 for key establishment, AES-256 and
SHA-384/512 for the symmetric suite. The shipped dual-arm line (§5b)
signs with the composite **ML-DSA-65+Ed25519** (level 3) — not the CNSA
2.0 parameter set.

- **The profile grammar.** `--pqc-profile <hybrid|cnsa2>` selects the
  PQC arm the signing lane emits. `hybrid` (the default) is §5b
  unchanged: the composite `ML-DSA-65+Ed25519` arm at
  `<asset>.pqc.asc`. `cnsa2` selects the ML-DSA-87 arm: the RFC 9980
  composite **ML-DSA-87+Ed448** (code point 31, librnp's algorithm name
  `ML-DSA-87+ED448` — OpenPGP carries no standalone ML-DSA algorithm)
  at `<asset>.ml-dsa87.asc`, signed over **SHA-512**. The arm's wire
  name is `ml-dsa87`, its profile is `cnsa2`; the classical arm's
  profile is `null`, the `pqc` arm's is `hybrid`. An unknown profile is
  a named usage error (64), never a coercion to the default.
- **The CNSA 2.0 key.** `tebako_signer::cnsa2::generate_cnsa2_key`
  mints a v6 ML-DSA-87+Ed448 primary (Certify + Sign usage) with no
  classical key material: no classical signing arm exists, so every
  signature the key makes is a level-5 PQC signature. A key that carries no
  ML-DSA-87+Ed448 subkey refuses the profile by name when the profile
  was requested — a requested profile is never silently downgraded to
  the hybrid arm or to a classical-only line.
- **Rotation / cross-signing from the shipped dual-arm keys.** The
  running dual-mode anchor (v6, §7) grows the CNSA 2.0 arm in place
  with `tebako_signer::cnsa2::add_cnsa2_signing_subkey` — the primary
  fingerprint, the `pqc` pin and the embedded identity carry over
  unchanged (§9's primary-vs-subkey rule) and the existing classical
  and ML-DSA-65+Ed25519 arms stay live. The transition: (1) add the
  arm; (2) publish a line with `tebako sign --pqc-profile cnsa2` — the
  classical `.asc` and the `.ml-dsa87.asc` arms both ride when the key
  carries the classical arm (or only the cnsa2 arm when it does not);
  (3) move consumers to the cnsa2 arm; (4) publish with
  `--require-pqc-only` (below), which stops emitting the classical arm
  and refuses a lane that cannot produce a PQC arm; (5) the classical
  arm's retirement is the same successor-statement rotation as §7. A
  v4 key cannot grow the arm (`PqcVersionMismatch`, §7's fresh-mint
  path).
- **The PQC-only policy.** `--require-pqc-only` on `tebako sign`
  (and `tebako-verify signature`) or `TEBAKO_REQUIRE_PQC_ONLY=1` in the
  environment (the grammar: `1`/`true`/`yes` on, `0`/`false`/`no`/unset
  off, anything else the named usage error):
  - **signing:** the classical `<asset>.asc` arm is NOT emitted, and the
    lane refuses by name (`pqc-only policy: …`) when no PQC arm (the
    requested profile's arm) can be produced — a classical-only bundle
    is never produced under the policy. The PQC arm still must verify
    (the declared-arms rule, §5b, applies unchanged).
  - **verification:** an artifact whose only declared arm is classical
    is refused by name — the report state is `pqc-only-refused` with
    finding code `pqc-only-classical-refused` (exit 71) naming the
    artifact and the policy. An artifact with a PQC-class arm (`pqc`
    or `ml-dsa87`) that verifies is accepted; any declared arm that is
    invalid or untrusted still fails as in §5b.
- **Verification classification (named, never silent).**
  `tebako-verify signature` names each arm by its sidecar suffix:
  `.asc` → `classical`, `.pqc.asc` → `pqc` (profile `hybrid`),
  `.ml-dsa87.asc` → `ml-dsa87` (profile `cnsa2`); the trusted outcome
  reports the algorithm (`ML-DSA-87+Ed448`) the pure-Rust engine
  verified. An arm whose algorithm the verifier does not implement is
  the named `unsupported` state (finding `signature-algorithm-unsupported`,
  exit 71) — never `invalid`, never a skip. The librnp-backed lanes
  (`tebako compliance verify`, install-time checks) verify the cnsa2
  arm through the same `verify_detached_full` path as every other
  signature.
- **The CBOM.** `tebako sbom --crypto [--pqc-profile hybrid|cnsa2]`
  emits the CycloneDX 1.6 cryptography BOM for the same subject (spec
  15 §8b); the compliance bundle carries it as `cbom.cdx.json` evidence
  (spec 45).

## 6. Tooling


`tebako-pkg sign` (detached `.asc` per artifact + signed `SHA256SUMS`)
and `tebako-pkg verify` (Trusted/Untrusted/Invalid per artifact).
Factory release flows invoke `tebako-pkg sign` in CI — on the keyless
path (§11) through the self-operated signing authority, with no key
material in CI; the armored, passphrase-protected signing-instrument
export in org secrets is the documented fallback (§11.7). The private
key never leaves the authority's key store or the secret store/hardware.

## 7. Ceremony status (roadmap 10)

The production root key ceremony was executed 2026-09-09: the classical
Ed25519 root `9E210CA8E9FDE9E6587740B2EFC3C250F7862A48` exists in the
offline store, `EMBEDDED_ROOT_FINGERPRINT` is filled, the fingerprint
and public key are published on tebako.org (the trust-anchor page and
`/.well-known/tebako-key.asc`), the CI secrets are wired (the finalize
job signs releases behind `TEBAKO_RELEASE_SIGNING_ENABLED`), and the
sign/verify drill was rehearsed against a released tebako-pkg before
go-live (trusted and tamper-invalid both proven).

Recorded deviations from the `docs/root-ceremony.md` runbook (roadmap
36), each with its follow-up: no PQC root and no pre-made successor
statement yet (the rnp line in use lacks ML-DSA — lands with the
tebako-crypto toolkit, roadmap 72); the CI signing-subkey export is
unprotected (tebako-signer passphrase-unlock follow-up — the unlock path
is SHIPPED, tebako#1381: the export can now ship passphrase-protected,
and §11's keyless signing moves the instrument out of CI so the fallback
becomes the passphrase-protected export, tebako#1276); software storage in
place of hardware tokens; the encryption subkey is X25519 in place of
day-one ML-KEM; the revocation certificate is the tool-generated
self-revocation. The full deviation record lives with the offline key
store.

**Keyless posture (tebako#1276, DESIGN LOCKED 2026-12-25).** §11 closes
the unprotected-export deviation as a design: the signing instrument
moves out of CI into the self-operated signing authority, and a
signing-enabled leg proves its GitHub Actions OIDC identity per request
to receive the detached signature — no long-lived private key in CI.
The signature is an ordinary OpenPGP signature from the same
root-certified instrument, so consumer verification is unchanged
(§11.6). The armored, passphrase-protected export stays the documented
fallback: loud, never the default, with passphrase unlock as its
prerequisite (§11.7 — SHIPPED, tebako#1381). The deviation is fully
closed when the first live keyless factory leg's evidence lands (leg
sign output + consumer verification log + the identity in the audit
journal; acceptance tracked in tebako#1276) and the fallback export is
passphrase-protected.

**Dual-mode realization (tebako#1186 — machinery SHIPPED in this
change, ceremony execution PLANNED).** The runbook's PQC root is
realized as a FRESH v6 dual-mode anchor: one key identity whose
certify-only Ed25519 primary carries a classical signing arm (the
Ed25519 signing subkey) AND the PQC arm (the composite
ML-DSA-65+Ed25519 signing subkey of RFC 9980) — one fingerprint to
pin, one trust record, both modes. The composite algorithms exist
only at v6, and RFC 9580 §10.1.1/§10.1.3 pin every subkey to its
primary's packet version, so the executed v4 classical root cannot
grow the arm (`tebako_signer::pqc::add_pqc_signing_subkey` refuses a
v4 primary with the named `PqcVersionMismatch` error; the arm
attaches only to a v6 identity). The classical→PQC transition is
therefore cross-KEY, not intra-key: the executed root signs the §2
successor statement to the dual-mode anchor at ceremony time, and
the "successor exists before it is needed" property is delivered by
that pre-made statement exactly as the runbook always intended. The
successor-statement machinery (§2's rotation, §8's revocation) is
unchanged. The ceremony machinery is
`tebako_signer::pqc::generate_dual_mode_key` (the fresh anchor mint)
plus `tebako_signer::pqc::add_pqc_signing_subkey` (the arm for an
existing v6 identity) on the vendored rnp-rs stack (rnp-rs 0.1.22 +
`pqc`, rnp-src 0.3.12, the librnp v0.19.0-rc.1 pin carrying the composite
export round-trip fix, rnpgp/rnp#2613); the runbook (`docs/root-ceremony.md`) is
updated to match. The deviation record closes: "no PQC root" → the
dual-mode anchor is generated by the same runbook ceremony; "no
pre-made successor statement" → the ceremony issues it from the
executed root to the dual-mode anchor; the ML-KEM half of runbook
item 5 → realized as the composite ML-KEM-768+X25519 encryption
subkey on the dual-mode anchor (spec 10's encryption arc enables
it).

**Trust-root transition (the anchor MINTED 2026-12-12).** The
dual-mode anchor was minted — `tamatebako root (dual-mode v6)
<root@tebako.org>`, primary fingerprint
`35E2CD4C9786D6F6AD8A1C31C89A8F23E00AF6B48863E3C1F10D93409659298E`
(64-hex, v6), classical arm `8FE4A3B50241ABBC3237737F8B44548828250A102493CE29AFBA29FF0CB77EAE`,
PQC arm `DC0597D58438E773A17EB7F1E6EEAE2A7E7D632E998A028F140A6DE92DF6FF11`
(RFC 9980 ML-DSA-65+Ed25519); both arms proved sign+verify Trusted at
the mint. It is published at
`https://www.tebako.org/.well-known/tebako-key.asc` and is the root IN
EFFECT on every build whose librnp can read a v6 key — every shipped
flavor (unix, windows-msvc, windows-gnu: tebako-signer requests the
`pqc` flavor on every target, rnp-src 0.3.12). The 2026-09-09 classical
v4 root `9E210CA8E9FDE9E6587740B2EFC3C250F7862A48` is its PREDECESSOR —
trusted for verification of everything published under it, archived at
`/.well-known/tebako-key-2026-09-09.asc` — and stays the root in effect
on a build whose linked librnp cannot read a v6 key (a classical system
librnp, or a build with the `pqc` feature off).

Recorded deviation: the §2 successor statement v4 → v6 was NOT issued —
the executed v4 root's secret was not available to the executing
operator — so trust does not move by a chain hop. The rotation
therefore ships as §5b's **dual-signature transition**, not a
single-key cutover: the classical `.asc` keeps issuing from the
predecessor root's instrument (every toolchain reads it — no tool
fails on an artifact published after the change), and `.pqc.asc`
issues from the anchor's composite arm where the publish is given the
second key.

Two properties, each proven before the switch:

- **The root in effect is probed, never assumed.** A classical-flavor
  librnp cannot load the v6 anchor at all (`Bad format`), and one
  unreadable packet fails a whole keyring's load — embedding the
  anchor on such a build would take every verification on it down. The
  signer probes its own librnp once (`tebako_signer::v6_anchor_readable`)
  and builds the root set from the answer; the librnp flavor has one
  owner (tebako-signer's manifest: `pqc` on every target — the Windows
  cross flavors resolved in rnp-src 0.3.12).
- **The CI signing instrument.** The org secret holds
  `tebako_signer::pqc::export_signing_instrument`'s cut — every subkey
  secret, the primary left PUBLIC — so it signs with the arms and
  nothing it holds can certify, rotate, or extend the root. librnp has
  no secret-subkeys-only export (a plain subkey export carries the
  primary's secret along, proven), so the cut is made at the packet
  level and fails closed unless the primary cannot sign with the
  result.

## 8. Revocation (locked 2026-07-27)

Rotation (successor statement) moves trust forward; REVOCATION kills a
key with no successor — for compromise or retirement:

```
-----BEGIN TEBAKO REVOCATION STATEMENT-----
format: TEBAKO-ROOT-REVOCATION-V1
fingerprint: <40-hex (v4) or 64-hex (v6) revoked root>
created: <unix seconds>
reason: compromise | retired | superseded
-----BEGIN PGP SIGNATURE-----
<detached signature from the REVOKED key itself (self-revocation)
 — or from the surviving PREDECESSOR root in a chain>
```

- A self-revocation is proof of possession; a predecessor-signed
  revocation covers a lost key (the predecessor authorized the chain).
- Consumers apply revocations from the successors dir alongside
  rotation statements: a revoked fingerprint is rejected even if it
  previously verified (fail-closed, named `RevokedKey` → exit 72).
- Revocations are additive files (`<fingerprint>.revoke.asc`), never
  edited history; the audit journal records every application.
- The ceremony doc (roadmap 36) includes rehearsing this once.
- Machine-readable grammar: `docs/spec/schemas/revocation-statement.yaml`
  (the successor statement grammar is
  `docs/spec/schemas/successor-statement.yaml`); the reference decoder is
  `crates/tebako-signer/src/root.rs` (`parse_revocation_statement`,
  `parse_successor_statement`).

## 9. Third-party identity and key distribution

First-party slices verify against the embedded tamatebako root (§2).
Third-party authors are not tamatebako; their slices and fat/slim
binaries verify against THEIR OWN keys, and the question that decides
everything is how a user's machine learns the right fingerprint. The
method is the three-channel pattern — no channel alone is trusted, two
channels agreeing are the trust event:

1. **The registry (location-as-identity, primary channel).** A registry
   ref pins an authenticated location (`tfs:github:metanorma/metanorma`
   is GitHub's guarantee that this is the metanorma org). The registry
   index carries a `signing:` block at its head: armored public key,
   fingerprint, and an optional canonical key URL. `tebako add-registry`
   fetches the index, verifies the block's key IS its declared
   fingerprint (an inconsistent block is the registry's malformation,
   exit 65 — never a trust question), displays the fingerprint and the
   cross-check URLs, and asks for confirmation (TOFU). On confirmation
   the key is pinned to `$TEBAKO_HOME/trust/<FINGERPRINT>.pub` and the
   registry's config book entry records the fingerprint
   (`signing_fingerprint:`) so re-adds short-circuit and `tebako keys
   list` shows the binding [shipped — tebako#617]. An already-trusted
   key (embedded root, keyring, an earlier pin) asks nothing.
   Non-interactive flows supply the expected fingerprint out of band via
   `--expect-fingerprint <hex>` — never a blind yes; a mismatch is the
   trust class (exit 72) printing both fingerprints.
2. **Out-of-band confirmation (second channel, never auto-trusted).**
   Authors publish the same fingerprint where their audience already
   trusts them: `https://<author-domain>/.well-known/tebako-key.asc`
   (the well-known convention), their docs/README, and for GitHub-hosted
   projects the org's `.github` repository (zero new infrastructure).
   The CLI prints these URLs for the user to compare; it never upgrades
   trust from the second channel silently.
3. **Fingerprint-addressed directories (no trust needed).** OpenPGP
   keyservers are used as directories: fetch BY fingerprint, authenticate
   the fetched key against the channels above. A swapped key has the
   wrong fingerprint by construction, so the directory itself needs no
   trust.

**Continuity is the security property.** After the first confirmation,
every artifact from that identity must verify against the pinned key.
A key mismatch fails closed (`SignerKeyChanged`, exit 72) and displays
both fingerprints; a valid successor chain (§8 rotation) forwards
automatically after displaying the chain proof, re-pinning the new key.

**A signature pin names the PRIMARY keyid — the identity, not the
instrument.** A well-formed release key signs data with a signing SUBKEY
(a certify-only primary never signs; the 2026-09-09 root is this shape),
so the signature's issuer keyid is the subkey's, while the identity a
registry pins is the primary's (its low 64 bits, 16 lowercase hex).
Verification therefore resolves the verified issuer to its primary
through the keyring before comparing (`tebako_signer::primary_keyid_of`);
a pin naming the issuer subkey directly also matches (exact compare
first). Consequence: rotating the signing SUBKEY under an unchanged
primary never invalidates existing registry pins. Publishers pin the
primary — `tebako-pkg sign` and `tebako publish` both report it (the
sign line names the primary keyid; when a subkey did the signing, the
issuer is reported alongside for transparency).

**Per artifact class:**

- Registry index: verified against the pinned registry key on every
  refresh.
- Payload slices: signed trailer verified against the author's pinned
  key; per-slot digests chain off it (§4).
- Runtime slices (tamatebako): the embedded root — nothing to register.
- Runtime slices (third-party — discovered through a registry's
  `kind: runtime` entry, spec 05 §2's registry-derived base): the
  publishing registry's pinned key — the channel that supplied the
  download base also anchors the key, so a third-party runtime adds no
  ceremony past the add-registry TOFU. The entry's `signature.keyid`
  must resolve to that pinned primary (mismatch → `SignerKeyChanged`,
  exit 72).
- Third-party fat/slim binaries: verified at install/import against the
  pinned author key (the same verify path); the author may ALSO
  OS-codesign with their own Developer ID — Apple/Microsoft gates then
  vouch at execution time, orthogonally and complementarily (spec 12 §5).

**The two distribution models decide what a warning is worth
(tebako#400).** Who made the trust decision, and when, differs by
package shape — the notice policy follows from it:

- **Fat binary (bootstrap + payload downloaded as ONE artifact).** The
  user's trust decision is explicit and happens ONCE, at download time —
  fetching the binary from a location they chose, like any binary
  download. A per-run signature warning on such a package is
  unactionable noise: the user cannot re-verify at run time what they
  already decided to fetch and run. The developer may therefore
  declaratively suppress it for every run of the package
  (`quiet_notices`, spec 23 §14 — shipped; the bit rides inside the
  signed region, and `TEBAKO_REQUIRE_SIGNED=1` still outranks it).
- **Separately-resolved lean payloads.** The package names its runtime
  and slices; the loader RESOLVES them at first run from whatever the
  registries serve at that moment. The download-time decision no longer
  covers the payload bytes — here the signature IS the trust mechanism
  (§4's verification points), and the warnings on unsigned resolutions
  stay justified and loud.

**Press signing (shipped — tebako#400 S1).** Signing stays per-package
OPT-IN (§3): a press with no signing declaration on any channel produces
the v1-unsigned trailer, byte-identical to pre-signing output, and never
touches key material. The declaration rides the `sign` registry setting
(spec 23 §14) through three channels, resolved **CLI → env → compose
document → default (unsigned)** — auto-sign must never surprise:

- `tebako press --sign` signs the produced package with the press-local
  key (generated and cached under `$TEBAKO_HOME/keys` on first explicit
  use, auto-registered into the local trusted keyring);
  `--sign=<keyid>` signs with the named secret key from
  `$TEBAKO_HOME/keys` — a keyid matching no key is a NAMED error raised
  before any heavy work, never a silent fallback to the default key.
- `TEBAKO_SIGN=1` is the machine-wide declaration and the compose
  document's `sign: true` the repo-carried one; both sign with the
  press-local key (a keyid is per-machine material and never rides a
  git-shared document).
- `--no-sign` (or `TEBAKO_SIGN=0`) wins over every lower channel. An
  opt-out that overrides a lower channel's `sign` declaration is LOUD —
  a stderr warning plus an audit-journal entry (`event=press-sign-opt-out`)
  — because silently dropping an authored signature declaration would be
  a quiet trust downgrade (invariant 9).

**Developer ergonomics (target UX; status in braces).** `tebako keygen`
creates a keypair in `$TEBAKO_HOME/keys/` and prints the fingerprint
with the exact text to paste into docs + the well-known location
[partial: key creation exists]; `tebako press --sign[=<keyid>]` signs
the produced package, with `TEBAKO_SIGN` / the compose `sign:` key as
the machine-wide and repo-carried declarations and `--no-sign` as the
loud opt-out [shipped]; `tebako publish`
signs every artifact + the index and writes the `signing:` block into
the registry index automatically [shipped in install-UX]; `tebako key
rotate` creates + signs + publishes a successor statement in one command
[planned]; revocation follows §8 [format locked].

**User ergonomics.** First-party: zero interaction, ever (embedded
root — the CLI carries the root public key, so first-party artifacts
verify Trusted on a fresh machine). Third-party: one informed consent
per author (the TOFU prompt),
then silent verification forever. `tebako keys list|remove` manage the
signing-key trust inputs (the keyring and the add-registry pin store)
[shipped — tebako#617; the `trust` verb family is the TLS CA store,
spec 22 §4]; `tebako doctor` re-verifies installed
artifacts against pinned keys [roadmap 50]. Unverified artifacts always
produce the loud warning + journal (§3); `TEBAKO_REQUIRE_SIGNED=1`
refuses them outright.

## 10. Key retrieval from the trust-anchor channel (locked 2026-09-18)

A signed artifact whose pinned `signature.keyid` is absent from the
local keyring used to be a dead end ("register the publisher's key,
then retry"). For keys ON THE TAMATEBAKO ROOT CHAIN the machine can now
close that gap itself: the pubkey is fetched from the trust-anchor
publication (§2's tebako.org channel) and admitted ONLY through the
chain — **trust never extends silently, and never extends by TOFU.**

- **The well-known grammar (the tebako.org publication owns these
  spellings; consumers flow them, never re-derive):**
  - `https://www.tebako.org/.well-known/tebako-keys/<keyid>.asc` — the
    armored public key whose PRIMARY keyid (16 lowercase hex) is
    `<keyid>`. The root's own key answers here as well as at the
    legacy `tebako-key.asc` (which stays the human-facing spelling).
  - `https://www.tebako.org/.well-known/tebako-successors/<predecessor-fingerprint>.asc`
    — the `TEBAKO-ROOT-SUCCESSOR-V1` statement (§2's rotation format)
    rotating FROM `<predecessor-fingerprint>` (40 uppercase hex).
  The directory is a DIRECTORY (§9.3's keyserver rule): a fetched key
  authenticates by chaining, never by the channel that served it.
  `TEBAKO_ANCHOR_BASE` overrides the publication base (air-gapped
  mirrors, tests) — an AVAILABILITY knob, never a trust knob: admission
  still requires chaining to the embedded root.
- **The admission rule.** A retrieved key is usable — for this
  verification and for registration into the trusted keyring — iff:
  1. its primary fingerprint IS the embedded root
     (`EMBEDDED_ROOT_FINGERPRINT` / `TEBAKO_TRUSTED_ROOT`); or
  2. it chains to a locally trusted root through verified successor
     statements: starting at the embedded root fingerprint, each hop
     fetches `tebako-successors/<current>.asc` and verifies the
     statement against the current root's key (the embedded public key,
     the trusted keyring, or a key retrieved and admitted earlier in
     the same walk); the walk ends at the retrieved key's fingerprint
     (admitted, basis = the verified path) or where no further
     statement exists (NOT admitted). The walk is bounded (8 hops) —
     a cycle is a dead end, not a hang; or
  3. it is already in the trusted keyring (no fetch at all).
  Anything else is the NAMED error `KeyRetrievalFailed` (exit 72, the
  trust-failure class): the message prints the retrieved key's
  fingerprint LOUDLY for out-of-band confirmation and names the manual
  path (`tebako keys import <file>`) — the same refusal shape as
  today, now with the fingerprint to compare. A `tebako-keys` URL that
  does not resolve (404) is the same named error class naming the URL.
- **Concurrency.** Retrieval is a tiny independent fetch and runs
  CONCURRENT with the plan's artifact streams (spec 05 §6); an
  artifact's signature verification starts when both its bytes and its
  key are present. A retrieved-and-admitted key is registered into the
  trusted keyring (§2's rotation rule: the loader TOFU-registers a
  verified successor) so the next verification is local.
- **The audit journal** records every retrieval: one row per event
  with the pinned keyid, the admitted fingerprint, the source URL, and
  the chain basis (`embedded-root` / `successor:<path>` /
  `already-trusted`) — trust events are exactly what the journal is
  for. Failed retrievals journal too (`event=key-retrieval-failed`).
- **`TEBAKO_OFFLINE=1` skips retrieval entirely** (no network): the
  verification keeps the pre-ceremony outcome — the pinned keyid is
  absent, the named untrusted-signer error (exit 72) stands.

## 11. Keyless signing — OIDC-backed CI identity (tebako#1276)

**Status: design LOCKED 2026-12-25; the exchange grammar and its
verification are SHIPPED (`tebako-signer::keyless`,
`docs/spec/schemas/sign-attestation.yaml`); the product-side half is
SHIPPED — the keyless sign verb (`tebako-pkg sign --keyless`), its
exchange client (`tebako-signer::keyless_client`) and the §11.7
passphrase-protected key unlock (`tebako-signer` `KeyPassphrase`) all
landed in tebako#1381; the signing authority service and the first live
keyless factory leg are PLANNED (tebako#1276).**
This section closes §7's "unprotected CI signing-subkey export"
deviation as a design: a signing-enabled factory leg holds no long-lived
private key. It asks a self-operated **signing authority** for the
detached signature, proving its identity per request with the GitHub
Actions OIDC token. The consumer verification path (§4, §5, §5b, §9,
§10) does not change in any detail: the signature is an ordinary OpenPGP
signature from the same root-certified instrument.

### 11.1 The shape

- **Self-operated authority, one per project.** The tamatebako project
  runs the signing authority. It holds the CI signing instrument — the
  `export_signing_instrument` cut (`tebako_signer::pqc`): every subkey
  secret, the primary public, the same cut today's org secret holds —
  in its own key store. CI holds no key material. The root primary, the
  successor statement and the revocations stay offline (§7, §8); the
  instrument cannot certify, rotate, or extend the root.
- **Per-request, per-job identity.** The leg presents the GitHub
  Actions OIDC token of the job that built the artifact
  (`ACTIONS_ID_TOKEN_REQUEST_URL` / `ACTIONS_ID_TOKEN_REQUEST_TOKEN`,
  audience = the authority's configured audience; the calling workflow
  grants `id-token: write`). The authority verifies the token,
  authorizes the request against its policy (§11.4), signs the posted
  bytes, and returns the detached signature(s) plus a signed
  **attestation** of the verified identity (§11.3).
- **No default service.** The authority's base URL and audience are
  explicit configuration in the factory leg (`TEBAKO_SIGNING_AUTHORITY`,
  `TEBAKO_SIGNING_AUDIENCE`); no product binary, no default and no
  consumer carries the URL. Consumer verification never contacts the
  authority: it stays key-vs-key against the root, offline, as §10
  requires. The policy admits only tamatebako repositories by identity —
  the authority's key is the tamatebako root's, and a third-party
  project cannot use it.
- **The signature is the one consumers already verify.** The authority
  signs with the root-certified instrument, so `<asset>.asc` /
  `<asset>.pqc.asc` are the wire shape a secret-signed leg produces,
  pin the same primary keyid (§9), and verify against the embedded root
  on every existing toolchain. No consumer learns a new format, key or
  endpoint.
- **Rejected alternative — per-job minted keys, and Sigstore.** A
  short-lived OpenPGP subkey minted per job is not a subkey the
  consumer's embedded root keyring knows; accepting it would add a
  delegation-verification path and a certificate fetch to every
  verifier, and would put an external identity service in the
  verification path. Keyless here changes how the SIGNER authorizes
  itself, never how a verifier decides.

### 11.2 The signing authority

- **One verb, stateless.** `POST <authority-base>/v1/sign`: no
  database, no artifact storage, no accounts. The request body is the
  artifact bytes; the authority hashes and signs them in memory and
  discards them. One audit row per request (§11.5).
- **Key custody.** The instrument lives in the authority's key store
  (KMS/HSM-backed where available; at minimum a sealed secret readable
  only by the authority process, never in CI env/secrets). The store
  entry is destroyed on revocation (§11.5). The authority's public
  identity is the root's: the instrument is certified by the root
  primary and consumers already trust it.
- **Request.**
  - `Authorization: Bearer <GitHub Actions OIDC JWT>`
  - `X-Tebako-Sign-Request: base64url-nopad(<canonical request body>)`
  - `Content-Type: application/octet-stream`; body = the artifact bytes
    (size-bounded by the authority's configured limit; over-limit is the
    named refusal `artifact-too-large`).
- **Response** (`200 OK`, `Content-Type: application/json`,
  `TEBAKO-SIGN-RESPONSE-V1`):
  `{"format": "TEBAKO-SIGN-RESPONSE-V1", "signatures": [{"arm",
  "asc"}], "attestation": "<armored TEBAKO SIGN ATTESTATION-V1>"}`. A
  refusal is `4xx` with `TEBAKO-SIGN-REFUSAL-V1`
  `{"format", "code", "detail"}`. The leg writes each `asc` as
  `<artifact>.asc` (arm `classical`) or `<artifact>.pqc.asc` (arm
  `pqc`), writes the attestation aside as evidence
  (`<artifact>.attestation` beside the artifact — never a release asset,
  §11.3), and then runs the same `tebako-pkg verify` step a
  secret-signed leg runs (§4). The client verifies every returned `.asc`
  and the attestation envelope against the trusted keyring through the
  unchanged consumer path (§11.6) BEFORE writing anything: a tampered,
  untrusted or mismatched answer leaves no file behind.
- **Arms.** The request names the arms it wants (`arms: classical` or
  `arms: classical,pqc` — §5b's arm spellings). An arm the authority
  cannot serve is the named refusal `arm-unavailable`, never a silent
  one-arm answer to a two-arm request. The attestation records each
  returned arm and the sha256 of its `.asc`.

### 11.3 The exchange grammar (`docs/spec/schemas/sign-attestation.yaml`)

Canonical-line bodies (UTF-8, LF, no comments) in the shape of the
§2/§8 statements; the schema card owns the field order, the optional
lines, the refusal codes and the policy grammar.

- **Request body** (`TEBAKO-SIGN-REQUEST-V1`):
  ```
  format: TEBAKO-SIGN-REQUEST-V1
  artifact: <asset name>
  digest: sha256:<64 lowercase hex>
  size: <bytes>
  arms: classical[,pqc]
  nonce: <32..128 lowercase hex>
  ```
  The canonical bytes are what `X-Tebako-Sign-Request` carries. The
  authority recomputes `sha256(body)` and the byte count and refuses a
  mismatch (`digest-mismatch`) before signing.
- **Attestation envelope** (`TEBAKO-SIGN-ATTESTATION-V1`): a
  canonical body framed by `-----BEGIN TEBAKO SIGN ATTESTATION-----`
  and a detached `-----BEGIN PGP SIGNATURE-----` block over the body,
  made by the same signing instrument — so the attestation verifies
  against the root keyring exactly like an artifact `.asc`. Body lines,
  in order (optional lines are present iff non-empty):
  ```
  format: TEBAKO-SIGN-ATTESTATION-V1
  artifact: <asset name>
  digest: sha256:<64 lowercase hex>
  request_sha256: <64 lowercase hex — sha256 of the canonical request body>
  signer_keyid: <16 lowercase hex — the PRIMARY keyid the signature pins>
  signing_subkey_keyid: <16 lowercase hex — the arm that signed>
  arm classical: <64 lowercase hex — sha256 of the classical .asc bytes>
  arm pqc: <64 lowercase hex — sha256 of the .pqc.asc bytes>        (optional)
  identity_issuer: <the token's iss>
  identity_subject: <the token's sub claim>
  repository: <owner/repo>
  repository_id: <numeric GitHub repository ID — the immutable identity>
  repository_owner_id: <numeric GitHub owner ID>
  workflow_ref: <the token's workflow_ref claim>
  job_workflow_ref: <the token's job_workflow_ref claim>             (optional)
  ref: <the token's ref claim>
  sha: <the token's sha claim>
  event_name: <the token's event_name claim>
  run_id: <the token's run_id claim>
  run_attempt: <the token's run_attempt claim>
  environment: <the token's environment claim>                      (optional)
  runner_environment: <the token's runner_environment claim>
  issued_at: <unix seconds>
  nonce: <the request's nonce>
  ```
  The attestation records the VERIFIED claims verbatim. It is evidence:
  **never a release asset** — the served-name set stays §5's; the leg
  prints the identity summary and journals it (§11.5), and may upload
  the attestation as a workflow artifact.

### 11.4 Identity proof (fail closed, before any signing)

- **Token verification.** The JWT's signature against GitHub's
  published JWKS (`https://token.actions.githubusercontent.com/`), the
  issuer exactly `https://token.actions.githubusercontent.com`, the
  audience exactly the authority's configured audience, `exp > now`,
  `nbf ≤ now + 60s` clock skew, and a lifetime
  (`exp − iat`) within the authority's configured maximum (default
  900 s). Failure is the named refusal `oidc-token-invalid`.
- **Policy.** An authority-side allow-list (the authority's own
  `keyless-policy` document, never in a factory or consumer repo):
  entries match on the immutable pair first — `repository_id` and
  `repository_owner_id` (the numeric GitHub IDs; names move on rename
  or transfer) — then `workflow_refs` (exact), `job_workflow_refs`,
  `refs` (glob), `event_names`, `environments`, `runner_environments`
  (`github-hosted` in the shipped entries), `artifacts` (glob over the
  requested name) and `arms` (every requested arm allowed). A request
  is authorized iff one entry matches every field; anything else is
  the named refusal `identity-not-authorized`.
- **No silent fallback.** An armed keyless leg whose request is refused
  fails the leg. The fallback path (§11.7) is a separate explicit mode.
- **Refusal codes** (`TEBAKO-SIGN-REFUSAL-V1.code`, carried into the
  client's named error): `oidc-token-invalid`, `identity-not-authorized`,
  `request-malformed`, `digest-mismatch`, `artifact-too-large`,
  `arm-unavailable`; the client adds `authority-unavailable` for a
  transport failure, `response-malformed` for an answer that is not the
  response/refusal envelope shape, `oidc-token-unavailable` when the job
  carries no GitHub Actions OIDC token endpoint
  (`ACTIONS_ID_TOKEN_REQUEST_URL` / `ACTIONS_ID_TOKEN_REQUEST_TOKEN`
  unset — the workflow lacks `id-token: write`) or the token request
  fails, `untrusted-signer` when a returned signature or the attestation
  does not verify `Trusted` against the trusted keyring,
  `signature-invalid` when one does not validate against the bytes, and
  `binding-mismatch` when the attestation does not bind to the
  request/artifact/signature bytes. Missing explicit configuration is
  `missing-authority` / `missing-audience` (no default). Every one is a
  named, fail-closed error.

### 11.5 Credential lifetime, audit, revocation

- **Lifetime.** The credential is the job's OIDC token: minted per job,
  audience-scoped to the authority, minutes-lived, never stored by the
  authority and useless to any other service. There is no reusable
  bearer secret in CI: the job's ability to obtain a signature ends
  when the job (and its token) ends. The returned signature and the
  attestation have no expiry — they are evidence.
- **Audit.** The authority keeps one immutable row per request:
  timestamp, outcome and refusal code, `repository_id`,
  `repository_owner_id`, `repository`, `workflow_ref`,
  `job_workflow_ref`, `ref`, `sha`, `run_id`, `run_attempt`,
  `environment`, `identity_subject`, artifact name, digest, arms,
  nonce, returned signature sha256(s), instrument keyid. Rows are
  retained with the release record (the authority's log is release
  evidence). The CI leg writes one `event=keyless-sign` journal row per
  artifact carrying the same identity fields and prints the identity
  summary: `event=keyless-sign artifact=… digest=… arms=… signer_keyid=…
  signing_subkey_keyid=… arm_classical=… [arm_pqc=…] nonce=… issued_at=…
  repository=… repository_id=… repository_owner_id=… workflow_ref=…
  [job_workflow_ref=…] ref=… sha=… event_name=… run_id=… run_attempt=…
  [environment=…] runner_environment=… identity_issuer=…
  identity_subject=…`, plus the `identity: …` summary line
  (`tebako-pkg sign --keyless` prints both).
- **Revocation.**
  - *Identity*: remove or narrow the policy entry — the next request
    from that repository/workflow/ref is refused
    (`identity-not-authorized`); there is no credential to revoke and
    an outstanding token expires in minutes.
  - *Audience*: rotate the audience string — every outstanding token
    fails the exact `aud` match.
  - *Instrument*: §8's revocation, with the CI instrument's subkey
    revocation pre-made at the ceremony (runbook §5) so compromise is a
    publishing exercise; destroy the authority's key-store entry in the
    same act. Consumers reject the revoked fingerprint (`RevokedKey`,
    exit 72) exactly as today.
  - *Authority outage*: the explicit fallback (§11.7) — never an
    automatic downgrade.

### 11.6 Consumer verification is unchanged (by construction)

- What a keyless leg publishes: the names and bytes §5 requires —
  `<asset>.asc`, `<asset>.pqc.asc` where declared, the same shard
  `signature` pins (primary keyid) — so every verification point of
  §4/§5/§5b/§9/§10 behaves identically: the embedded root verifies the
  signature, registry pins match, `TEBAKO_OFFLINE=1` works, the
  size-gated bootstrap needs nothing new, and registry pins need no
  churn (same primary keyid).
- The attestation is evidence, not a trust gate — the same rule as
  §5's advisory evidence block. No consumer reads it; a consumer that
  has it MAY verify it against the root keyring (it is an ordinary
  detached signature over its body), and nothing requires it.
- The shipped prototype proves the property directly
  (`crates/tebako-signer/src/keyless.rs`, `tests/keyless.rs`): a
  signature made with an `export_signing_instrument` cut verifies
  `Trusted` through the unchanged `verify_detached_full` path against a
  keyring of the primary's public key, and existing signatures verify
  as before.
- The product-side verb proves it end to end (tebako#1381): the exchange
  client (`tebako-signer::keyless_client`, `tests/keyless.rs`) against a
  scripted authority, and `tebako-pkg sign --keyless` against a scripted
  loopback authority (`crates/tebako-pkg/tests/keyless_sign.rs`, the
  real binary) — every returned `.asc` verifies `Trusted` against the
  keyring, and every refusal, tamper and binding mismatch fails named
  with nothing written.

### 11.7 The fallback — the long-lived subkey export stays a documented path

- The release tooling selects the mode explicitly: a factory leg sets
  `TEBAKO_RELEASE_SIGNING_MODE=oidc` for keyless signing (requires
  `TEBAKO_SIGNING_AUTHORITY` and `TEBAKO_SIGNING_AUDIENCE`, reads NO
  key secret) or leaves it unset / `key-file` for today's key-file mode
  (`TEBAKO_RELEASE_SIGNING_KEY`, `TEBAKO_PQC_RELEASE_SIGNING_KEY`). Any
  other value is a named failure, never a guess.
- The fallback is the armored, **passphrase-protected** signing
  instrument export in the org secret. Its use is loud: the leg prints
  the mode and journals `event=signing-mode mode=key-file`. It exists
  for the authority's outage (break-glass), the migration window, and a
  lost-authority disaster — never as a silent downgrade.
- **Passphrase unlock (SHIPPED, tebako#1381).** `tebako-signer` unlocks
  a protected secret key from a non-argv passphrase source:
  `TEBAKO_SIGNING_KEY_PASSPHRASE` (the value) or
  `TEBAKO_SIGNING_KEY_PASSPHRASE_FILE` (a path to a file whose first
  line is the passphrase). The key file alone still identifies (the
  public half re-exports); the passphrase is consulted only when a sign
  arm is locked. Fail closed named: `passphrase-missing` (a protected
  key with no passphrase source and no usable unprotected signing
  subkey), `passphrase-invalid` (a passphrase that does not unlock it),
  `passphrase-source-ambiguous` (both sources set),
  `passphrase-source-unreadable` (the file is unreadable or empty). An
  unprotected key needs none. The sign path attempts the signature and
  lets the engine answer: a protected **primary** whose signing subkey
  is unprotected and unlocked — the `gpg --export-secret-subkeys` shape
  the org's `TEBAKO_RELEASE_SIGNING_KEY` carries — signs with that
  subkey and needs no passphrase; `passphrase-missing` is raised only
  after a password refusal with no unprotected signing subkey to use
  (tebako#1411's factory break: probing the primary handle's protection
  flags first refused that key and stopped every factory publish on
  v2.8.112's `tebako-pkg`). `tebako-pkg sign --key-file` (and `tebako
  sign --key-file`) use the same path, so the fallback export can ship
  protected; the ceremony's re-cut of the org secret is the remaining
  owner-side act.
- While both modes exist, the same instrument signs both (the same
  primary keyid pins): a leg switching modes changes nothing for
  consumers.

### 11.8 Migration — one factory leg (tebako-runtime-ruby)

In order; each step is reversible until step 5:

1. **Provision the authority** (owner; offline key store + authority
   host): install the CI signing instrument — re-cut from the offline
   root with `export_signing_instrument` if in doubt — into the
   authority's key store; pre-make and store the CI instrument's subkey
   revocation (runbook §5); set the repo variables
   `TEBAKO_SIGNING_AUTHORITY` and `TEBAKO_SIGNING_AUDIENCE`; add this
   factory's policy entry: its `repository_id` + `repository_owner_id`,
   `workflow_refs` of `publish.yml` and
   `_build-platform.yml@refs/heads/main` (`job_workflow_refs` for the
   reusable workflow), `refs: [refs/tags/v*]`,
   `event_names: [push]`, `runner_environments: [github-hosted]`,
   `artifacts: [tebako-runtime-*]`, arms `[classical]` (add `pqc` once
   the second arm is proven).
2. **Tooling** (tebako-release signer + the pinned `tebako-pkg`): the
   signer gains the `oidc` mode — no key materialization; for each
   stale target it calls the keyless sign verb (`tebako-pkg sign
   --keyless --authority <url> --audience <aud> --no-sums <name>`,
   SHIPPED in tebako#1381; `--authority` / `--audience` fall back to
   `TEBAKO_SIGNING_AUTHORITY` / `TEBAKO_SIGNING_AUDIENCE` when omitted),
   which obtains the job's OIDC token, posts the request with the
   artifact bytes, verifies the returned signature(s) and the
   attestation against the trusted keyring, writes `<name>.asc`
   (/`.pqc.asc`), writes the attestation beside the artifact as
   `<name>.attestation` (evidence, never a release asset) and journals
   `event=keyless-sign` with the identity summary. `--arms classical,pqc`
   requests both arms (default `classical` — a policy entry that allows
   only `classical` refuses a two-arm request, §11.4). The verb prints
   the summary (`signed <n> artifact(s) with key <primary keyid>`, the
   `identity: …` line and one `event=keyless-sign …` line per artifact).
   The existing `tebako-pkg verify` and `.asc` convergence steps follow
   unchanged.
3. **Workflow sketch** (one leg — the `_build-platform.yml` publish job
   already holds `id-token: write` for the SLSA attestation arm):
   ```yaml
   - name: Sign the leg's release assets (spec 09 §11 — keyless)
     env:
       TEBAKO_RELEASE_SIGNING_ENABLED: ${{ vars.TEBAKO_RELEASE_SIGNING_ENABLED }}
       TEBAKO_RELEASE_SIGNING_MODE: oidc
       TEBAKO_SIGNING_AUTHORITY: ${{ vars.TEBAKO_SIGNING_AUTHORITY }}
       TEBAKO_SIGNING_AUDIENCE: ${{ vars.TEBAKO_SIGNING_AUDIENCE }}
       # no TEBAKO_RELEASE_SIGNING_KEY / TEBAKO_PQC_RELEASE_SIGNING_KEY here
       SIGN_ONLY_STEMS: ${{ steps.stems.outputs.value }}
       TEBAKO_RELEASE_TAG: ${{ inputs.release_tag }}
     run: bundle exec tebako-release sign
   ```
   A job that sets `environment:` carries that claim — the policy lists
   it when present.
4. **Rehearsal** (non-production): a rehearsal tag exercises the leg's
   keyless path; assert the `.asc` verifies Trusted against the
   embedded root (`tebako-pkg verify`), the journal carries
   `event=keyless-sign` with the identity, and the job environment
   carries no signing secret.
5. **First live release, one leg**: flip that leg to `mode: oidc`,
   publish, and verify the release through the consumer flow. Record
   the run id, the attestation, the journal row and the authority audit
   row in tebako#1276. Acceptance: zero long-lived signing secrets in
   that leg's CI configuration.
6. **Roll out**: the remaining legs of the factory, then the other
   factories (one policy entry each). The key-file secret stays as the
   documented fallback; it leaves a leg's env only after that leg's
   keyless path is proven.
7. **Ceremony record**: the runbook's §7 CI-secrets step reads the
   keyless posture; §7's deviation closes when step 5's evidence lands
   and the fallback export is passphrase-protected.

## 12. RNP is the sole OpenPGP implementation (tebako#1452, owner-locked 2027-01-01)

**RNP is the ONLY OpenPGP implementation in the product.** Every OpenPGP
operation the toolchain performs — detached signing and verification,
key parsing and key generation, the root ceremony, the release-index and
per-asset signature checks, the keyless exchange (§11) and the ENC
transform's PKESK wrap/unwrap (spec 10 §2) — runs through the RNP stack:
`rnp-rs` → `rnp-sys` → `rnp-src` (librnp, plus the two compression
sources it vendors) with `botan-src` (Botan) as the crypto engine. There
is no second OpenPGP implementation in the product, and none may be
added — no Sequoia (`sequoia-openpgp` or any `sequoia-*`), no `rpgp`, no
`pgp`/`pgp2`, no `gpgme`/`gpg-error`/`gnupg` binding, no
`openpgp-card`, no nettle/hogweed backing, no hand-rolled OpenPGP crypto.
Adding one is a spec change, not a dependency bump.

The owner decision (2027-01-01) re-affirms the RNP stack against the
earlier "pure-Rust OpenPGP" proposal: librnp + Botan are the sanctioned
OpenPGP engine and the zero-C work applies to the image backends (spec
20, spec 11), **explicitly excluding** librnp and Botan.

### 12.1 The rule, the CI gate, and the C/C++ exception list

**The gate.** `.github/workflows/lib/check-openpgp-sole-rnp.rb` (run in
the `fmt` job of ci.yml on every PR and push, with `--self-test`) fails
the build when any non-RNP OpenPGP crate appears anywhere in the
workspace:

- a dependency key (normal / dev / build / workspace / target-specific
  table), a `package = "..."` rename, or a `[patch.*]` key of any
  `Cargo.toml` in the tree;
- a package record in any `Cargo.lock` (the lock is gitignored — the gate
  scans it when present, and always scans the manifests);
- a link directive naming a non-RNP OpenPGP library
  (`#[link(name = "...")]`, `cargo:rustc-link-lib=...`).

Allowed crate names are exactly the RNP stack: `rnp-rs`, `rnp-sys`,
`rnp-src`, `botan-src`, `botan-rs`. The gate also asserts the positive
invariant: the crypto owner (`crates/tebako-signer`) still depends on
`rnp-rs`. The script's self-test plants a non-RNP crate in a scratch
tree — manifest, lockfile, renamed dependency, dev-dependency,
target-specific nettle, and FFI link directives — and proves each one is
refused.

**C/C++ exception list (spec 00 invariant 3).** C/C++ and CMake exist
only in:

1. **`dwarfs-t`** — libdwarfs-t, the DwarFS image format library (the
   `dwarfs-rs` path dependency);
2. **squashfs (legacy)** — `crates/sqfs-sys`, the C shim over
   squashfs-tools-ng (spec 11);
3. **the vendored RNP/Botan stack** — `rnp-src` (librnp, json-c, zlib
   1.3.1, bzip2 1.0.8) and `botan-src` (Botan 3.14.1), the sanctioned
   OpenPGP engine;
4. the small in-repo C shells already named elsewhere: the driver's
   macOS loader interposition dylib (`crates/tebako-driver/
   loader_interpose.c`, spec 22) and test-only C probes under
   `*/tests/fixtures`;
5. **upstream ruby's own C** — vendored upstream in the factories, never
   authored here.

Everything else is Rust, pure Ruby tooling, or Docker. No CMake we
author (`rnp-src`'s build script is upstream's).

### 12.2 The one exemption: the verify-only pure-Rust subset in `tebako-verify`

**Decision record (tebako#1452, 2027-01-01).** `crates/tebako-verify`
carries a pure-Rust OpenPGP verifier built for the size-gated standalone
offline verifier (spec 49 §3, **< 3 MiB**). #1452 put two options to the
owner — (a) converge it onto librnp, accepting a size-budget change, or
(b) a narrow, documented verify-only exemption. **The owner's decision is
(b): the exemption stands, bounded as below; convergence is tracked in
tebako#1471.**

The audit behind the decision (recorded here and in spec 49 §3):

- **What it is.** `crates/tebako-verify/src/openpgp` (~1,500 lines)
  decodes ASCII armor (radix-64 + CRC-24) and old/new-format packets,
  parses v4/v6 public-key and signature packets (fingerprints, keyids,
  the v6 salt, subkey binding `0x18` with embedded `0x19`), and verifies
  detached 0x00 signatures over the RFC 9580 §5.2.4 digest. Signature
  algorithms: 22 EdDSALegacy, 27 Ed25519, 30 ML-DSA-65+Ed25519, 31
  ML-DSA-87+Ed448; hashes: SHA-1, SHA-256, SHA-384, SHA-512. Primitives
  already in the tree: `ring` (Ed25519 + digests), `fips204` (ML-DSA-65/
  87), `ed448-goldilocks` + `sha3` (Ed448/SHAKE256). Classification is
  Trusted / Untrusted / Invalid — the same vocabulary as
  `tebako_signer::VerifyOutcome`.
- **Verify-only, by construction.** The module exposes no signing, no key
  generation, no encryption and no key wrapping; the toolchain signs
  through `tebako-signer` (librnp) alone.
- **Where it is used.** Only the standalone `tebako-verify` binary
  (`signature`, `bundle`, `certificate`, `compliance`, `verdict`,
  `reproduce`, `policy` — via the engine-independent
  `tebako_verify::sig::SignatureVerifier` seam) and the same crate's
  tests. `tebako-cli` links the same verification rules through the same
  seam but supplies the librnp engine (`tebako_cli::rnp_verify`), so the
  two verification paths share every rule and differ only in the
  primitive.
- **Why not (a).** Converging means linking librnp + Botan — the chain
  that makes `tebako-pkg` ~15 MB — into the one binary whose reason to
  exist is running on an air-gapped host with no tebako and no compiler,
  under a 3 MiB gate. The budget change would be a reviewed spec 49 §6
  amendment (gate constant `BOOTSTRAP_SIZE_BUDGET`), which is exactly the
  open question of tebako#1471. Measured at the decision
  (aarch64-apple-darwin, release profile, rustc 1.95.0): the standalone
  binary is 1,300,592 bytes (~1.24 MiB) with this engine.
- **The exemption's bounds (normative):** verify-only; the algorithm
  allowlist above (anything else is the named `unsupported` refusal,
  never "invalid"); no new OpenPGP crate (the §12.1 gate refuses it); no
  new crypto primitive family without a spec change; parity with librnp
  proven by `crates/tebako-verify/tests/openpgp_parity.rs` (rnp-rs, minted
  fixtures, every arm, tamper detection, the composite both-arms rule).
  Any expansion beyond these bounds returns to the convergence question
  (tebako#1471).

### 12.3 The trust anchor: pinned librnp and Botan

The pinned revisions ARE the trust anchor of every signature the
toolchain verifies. A pin bump is a reviewed change: it updates
`security/vendored-crypto.yaml` (the pin graph of record, schema
`docs/spec/schemas/vendored-crypto-pins.yaml`) and re-runs the parity
suites in the same PR. Resolved pins at this spec's revision (a fresh
workspace resolution, 2027-01-01):

| component | pin | owned by |
|---|---|---|
| `rnp-rs` (crate `rnp`) | 0.1.22, features `vendored` + `pqc` (uniform on every target) | `crates/tebako-signer/Cargo.toml` (the crypto owner) |
| `rnp-sys` | 0.1.4 | rnp-rs's dependency — the FFI + link layer |
| `rnp-src` | 0.3.13 (floor `>=0.3.12` in tebako-signer's `[build-dependencies]`) | rnpgp/rnp-rs |
| librnp | `RNP_REF = v0.19.0-rc.1` (`RNP_VERSION = 0.19.0-pre`) | rnp-src's pin; upstream rnpgp/rnp |
| `botan-src` | 0.31401.0 (Botan 3.14.1); workspace `[patch.crates-io]` pins git rev `6a0d944551f1ca36de1a41cb982f8addb815a5a8` of `ronaldtse/botan-rs` | workspace `Cargo.toml` (target-ABI/nmake fix, vendored tarball, MSVC 19.52 visitor patch — randombit/botan#6210, tebako#1283) |
| zlib | 1.3.1 | rnp-src `ZLIB` (`src/links.rs`) |
| bzip2 | 1.0.8 | rnp-src `BZIP2_VERSION` (`src/lib.rs`) |
| json-c | 0.17 | rnp-src `JSON_C` (`src/links.rs`) — declared, not linked on the librnp 0.19 line (nlohmann/json is vendored) |

The advisory feed for this graph is the vendored-crypto CVE monitor
(docs/vulnerability-process.md §6, `.github/workflows/
cve-advisory-monitor.yml`, `crates/tebako-advisory`). The PQC arms
(ML-DSA-65+Ed25519 and ML-DSA-87+Ed448, §2 and §5c) ride the `pqc`
flavor unchanged.

### 12.4 The one replacement candidate: the vendored zlib and bzip2 sources

`rnp-src` builds librnp beside two vendored compression libraries —
zlib 1.3.1 and bzip2 1.0.8 — from C source. Those two, and nothing else
in the RNP stack, are a sanctioned replacement candidate: a C-ABI
staticlib backed by pure-Rust codecs (`omnizip`'s `libdeflate` for the
zlib ABI and `bzip2` for the libbz2 ABI), with `rnp-src` linking the
external archives instead of compiling the C sources. The upstream build
option is tracked at rnpgp/rnp-rs#159 (`-DZLIB_LIBRARY` /
`-DBZIP2_LIBRARY_RELEASE` passthrough, or a `system-zlib`/`system-bzip2`
feature). Until upstream lands it, the default vendored build stands as
shipped here — no patch, no fork. librnp and Botan are not candidates.

### 12.5 Build cost of the RNP stack (measured)

Measured by `ci/rnp-build-metrics.sh` (the reporting tool for this
section; `--build` times a cold build of `tebako-signer`, the crate that
owns the RNP flavor, and lists the static archives the linker consumes).

Cold `cargo build -p tebako-signer` (dev profile,
`CARGO_PROFILE_DEV_DEBUG=0`), aarch64-apple-darwin, rustc 1.95.0, clean
target dir, 2027-01-01: **27m26s** total — of which the `rnp-sys` build
script (the vendored C/C++ compile of Botan 3.14.1, librnp, libsexpp,
zlib 1.3.1 and bzip2 1.0.8) is **1424.68 s (23m45s)**; every Rust crate
around it compiles in seconds. The static archives the linker consumes
from that build: `libbotan-3.a` 307,795,560 B (~293.5 MiB — Botan's own
`-g -O3` configure), `librnp.a` 3,004,920 B, `libsexpp.a` 90,864 B,
`libz.a` 104,840 B, `libbz2.a` 84,424 B. zlib + bzip2 together are
189,264 B (~185 KiB): substituting them (§12.4) is an audit-surface
change, not a size one. The linked, stripped release binary is far
smaller than the archive set (the `tebako-pkg` release binary is ~15 MB).
Reproduce: `bash ci/rnp-build-metrics.sh --build --target-dir <clean
dir>`.
