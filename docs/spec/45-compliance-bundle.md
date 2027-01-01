# 45 — The compliance bundle: one signed CRA/VEX evidence artifact

**Status: SHIPPED** (`tebako compliance bundle` and `tebako compliance
verify` are in tebako-cli; the schema SSOT is
`docs/spec/schemas/compliance-bundle.yaml`). Owner:
`crates/tebako-cli/src/compliance.rs`; the reused evidence owners are
`crate::sbom` (CycloneDX 1.6), `crate::provenance` (in-toto/SLSA),
`tebako-pkg::sign` (detached OpenPGP arms), and `tebako-advisory` (the
advisory ledger model).

## 1. The property

CRA and enterprise procurement ask the same questions for every shipped
artifact: what is inside, how was it built, can an auditor verify it
without network access, and which known vulnerabilities affect or do not
affect these bytes. `tebako compliance bundle` answers them with ONE
self-contained directory (optionally packed as a deterministic
`tar.gz`), and `tebako compliance verify` checks every claim offline.

```
tebako compliance bundle (--payload <image.tfs | name[@version]>
                          | --runtime-image <env-image.tfs>
                          | --runtime-exe <exe> --crates <capture.json> --version <ver>
                          | --release-assets <dir>)
                         [--closure <path>] [--ecosystem <e>] [--triplet <t>]
                         [--tag <tag>] [--release <ref>]
                         [--advisories <ledger.yaml>]
                         [--provenance <statement.json>]
                         [--reproducibility <verdict.json>]
                         [--key <keyid> | --key-file <path>]
                         [--pqc-key <keyid> | --pqc-key-file <path>]
                         --out <dir> [--archive tar.gz]
tebako compliance verify <bundle-dir-or-archive>
```

Every claim in the bundle is generated from data tebako already owns —
nothing is hand-written. The subject inputs reuse the spec 15 §8/§8a
SBOM lanes verbatim: `--payload` takes a `.tfs` path or a store
`name[@version]`, `--closure` / `--ecosystem` select the payload
inventory, `--runtime-image` is the runtime env-image lane,
`--runtime-exe` (with `--crates`, `--version`, optional `--name`,
`--engine`, `--engine-version`) is the build-time crate-capture lane,
and `--release-assets` (§2.3) bundles a whole release from its
published SBOM documents. At least one subject input is required;
multiple subjects may be combined (payload + runtime image + runtime
exe), one SBOM document per subject. `--tag` / `--release` record the
release context and supply the synthesized provenance statement's
`release` (default `local`).

## 2. Bundle layout

```
<bundle>/
  compliance.json                     the schema-versioned manifest (below)
  sbom.cdx.json                       primary subject CycloneDX 1.6 SBOM
  cbom.cdx.json                       the cryptography BOM (CycloneDX 1.6 CBOM, spec 15 §8b)
  sbom.runtime-image.cdx.json         extra SBOM per non-primary subject
  sbom.runtime-exe.cdx.json           (only when that subject is present)
  sbom.<asset>.cdx.json               extra SBOM per --release-assets subject
  provenance.intoto.json              in-toto Statement v1 / SLSA Provenance v1.1 (spec 53 §1)
  advisories/
    advisory-ledger.yaml              advisory ledger snapshot (or empty ledger)
  vex.json                            OpenVEX 0.2.0 document
  csaf.json                           CSAF 2.0 VEX profile document (spec 53 §4)
  reproducibility.json                optional (only with --reproducibility)
  README.txt                          exact offline verify commands + honesty notes
  signatures/
    <evidence-relpath>.asc            classical detached signature (when signed)
    <evidence-relpath>.pqc.asc        PQC arm (when the key carries one)
    <subject-basename>.sha256         per-subject sha256 sidecar (always)
    <subject-basename>.sha256.asc     signature over the sidecar (when signed)
```

`csaf.json` is the bundle's CSAF 2.0 advisory export (role `csaf`,
compliance-bundle schema card MINOR 4): the same advisory ledger and
inventory as `vex.json`, rendered as a CSAF 2.0 VEX profile document
(`document.category: csaf_vex`, spec 53 §4). `compliance verify` validates
it through the CSAF structural gate and requires every product it names
to be an SBOM component; a bundle built before the document existed (no
`csaf` evidence) still verifies.

`cbom.cdx.json` is the compliance bundle's CBOM evidence (role `cbom`,
always emitted by `tebako compliance bundle` over the primary subject's
identity; `tebako compliance verify` validates its CycloneDX 1.6
structure when present — a bundle built before the CBOM existed still
verifies).

The primary subject in input order (`--payload`, then `--runtime-image`,
then `--runtime-exe`; `--release-assets`: the first SBOM by file name)
owns `sbom.cdx.json`; additional subjects own
`sbom.<role>.cdx.json` (or `sbom.<asset>.cdx.json` in the release-asset
lane, §2.3). The advisory snapshot is always present: when
`--advisories` is not supplied, a valid empty ledger
(`schema_version: 1`, `entries: []`) is emitted and its evidence entry
records `"source": "empty"` — never omitted, never invented. When
`--reproducibility` is absent, `reproducibility.json` is omitted and
`compliance.json` records `{"included": false, "note": ...}`.

### 2.1 Signing and the unsigned claim

Signing is **opt-in and explicit**: the classical arm is emitted only
when `--key <keyid>` or `--key-file <path>` is supplied (the same key
resolution as `tebako sign`, via `tebako-pkg::sign`); the PQC arm is
emitted when the signing key carries its RFC 9980 composite subkey or
when `--pqc-key`/`--pqc-key-file` names a separate PQC key (requires the
classical key). Each evidence file, the subject `.sha256` sidecars, and
`compliance.json` itself carry a detached arm under `signatures/`.

When no signing key is supplied the bundle is emitted **unsigned**: the
CLI prints an `UNSIGNED` warning on stdout and stderr, `README.txt` says
`SIGNED: NO`, and `compliance.json` records `"signed": false`,
`"signer": null`, an `unsigned_note`, and `signatures.arms: []` (the
per-subject `.sha256` sidecars remain). A bundle never silently pretends
to be signed. The signing key's public half is registered into the
signing host's `$TEBAKO_HOME` trusted keyring; an auditor verifies with
the signer's public key in their own keyring (`tebako keys import`).

### 2.2 The deterministic archive

`--archive tar.gz` creates `<out>.tar.gz` beside the bundle directory.
Packing is deterministic: entries are sorted by path, tar metadata is
fixed (mtime = `SOURCE_DATE_EPOCH` when set and parseable, else 0;
uid/gid 0; mode 0644 files / 0755 dirs), and the gzip header mtime is 0.
With the same inputs and `SOURCE_DATE_EPOCH` pinned, two bundles pack
byte-identically. `verify` accepts either the directory or the archive.

### 2.3 The release-asset lane (tebako#1390)

`--release-assets <dir>` composes one bundle for a whole RELEASE from the
evidence the release already publishes (§10 wires the product release).
`<dir>` holds the release's `*.cdx.json` SBOM documents (one per released
part, spec 13 §5a) and the per-asset `<asset>.sha256` sidecar each
document describes. Every SBOM is one subject, role `release-asset`:

- the subject identity is the SBOM's `metadata.component`: `name` is the
  released asset's file name, with its `version`, `purl` and `sha256`;
- the SBOM document is copied verbatim (it is the build-time evidence —
  the lane never re-generates or rewrites it);
- every subject is anchored to its release sidecar: `<name>.sha256` must
  sit in `<dir>`, name the same artifact, and declare the same sha256 as
  the SBOM's `metadata.component` hash — a disagreement, a missing
  sidecar, or an empty SBOM set is a named refusal (65), never a guessed
  digest;
- the primary SBOM (first by SBOM file name) is `sbom.cdx.json`; every
  other SBOM is `sbom.<asset>.cdx.json`; each subject's sidecar is
  written under `signatures/<asset>.sha256`;
- the lane is exclusive with `--payload` / `--runtime-image` /
  `--runtime-exe` (one bundle describes one subject set), and takes none
  of `--closure` / `--ecosystem` / `--triplet` or the exe flags (64) —
  the release's SBOM documents already carry the platform evidence;
- subjects sort by SBOM file name; the released artifact bytes are not
  carried in the bundle (as for every lane — the bundle records the
  subject's digest and sidecar; the bytes live on the release and match
  it).

## 3. `compliance.json`

Schema-versioned, additive-only JSON. Key set (order is deterministic;
see `docs/spec/schemas/compliance-bundle.yaml`):

| key | type | meaning |
|---|---|---|
| `compliance_bundle_schema` | int | 1 forever; additive-only. Absent/other → named refusal (65) |
| `generated_at` | RFC 3339 string | `reproducible_stamp`: `SOURCE_DATE_EPOCH` pinned, else wall clock |
| `generator` | `{name, version}` | `tebako` + the CLI version |
| `tag` / `release` | string or null | the `--tag` / `--release` context inputs |
| `signed` | bool | whether signature arms were emitted |
| `signer` | `{keyid, pqc_keyid}` or null | the primary signing keyid; `pqc_keyid` names the PQC arm's key when one was emitted; null iff unsigned |
| `unsigned_note` | string (unsigned only) | the loud unsigned notice |
| `subjects` | array | one entry per subject artifact (below) |
| `evidence` | array | every evidence file except `compliance.json` and `signatures/` (below) |
| `provenance_source` | `synthesized` \| `supplied` | how `provenance.intoto.json` was produced |
| `reproducibility` | `{included, note}` or `{included, path, sha256}` | the optional verdict record |
| `vex_summary` | `{statements, affected, not_affected, under_investigation}` | counts; verify checks them against `vex.json` |
| `signatures` | `{arms: [...], sidecars: [...]}` | the detached arms and subject sidecars |

**`subjects[]` entry**: `role` (`payload` \| `runtime-image` \|
`runtime-exe` \| `release-asset`; the first three are unique per bundle,
`release-asset` repeats — one per released part), `name`, `version`,
`purl`, `sha256` (the subject artifact's digest), `kind` (SBOM property
or null), `triplet` (SBOM property or null), `file` (subject basename),
`sbom` (the SBOM evidence path covering it), `sidecar`
(`signatures/<file>.sha256`).

**`evidence[]` entry**: `path` (safe relative path), `role` (`sbom` \|
`cbom` \| `provenance` \| `vex` \| `csaf` \| `advisories` \| `readme` \| `reproducibility`),
`sha256`, `size`, and `source` where it applies (`provenance`:
`synthesized`/`supplied`; `advisories`: `supplied`/`empty`;
`reproducibility`: `supplied`).

**`signatures.arms[]` entry**: `path` (under `signatures/`), `arm`
(`classical` \| `pqc`), `keyid`, `covers` (a bundle-relative file: an
evidence path, `compliance.json`, or a sidecar path).

**`signatures.sidecars[]` entry**: `path`, `artifact` (the subject
basename), `sha256`; the file content is the one-line
`<sha256>  <artifact>` sha256sum spelling.

`provenance.intoto.json` is the publish statement shape
(`tebako_verify::provenance`: in-toto Statement v1 with the SLSA
Provenance v1.1 predicate, spec 53 §1): when `--provenance
<statement.json>` is supplied it is validated through the one statement
grammar (shape + coverage of every subject digest; the legacy v1
predicate is still accepted) and copied verbatim, with source `supplied`;
otherwise the statement is synthesized from the subject inputs with
source `synthesized` (never claimed as a release attestation). `reproducibility.json` is copied verbatim from
`--reproducibility`, validated as JSON, and referenced by digest.

## 4. The advisory snapshot

`--advisories <ledger.yaml>` accepts the `tebako-advisory` ledger
grammar (`docs/spec/schemas/cve-ledger.yaml`: `schema_version: 1` +
`entries:` of `AdvisoryEntry`) and is parsed through the crate's
validator (fail closed, exit 65). The snapshot is copied verbatim into
`advisories/advisory-ledger.yaml`. The compliance snapshot additionally
admits the `under-investigation` status (shared model, cve-ledger schema
MINOR 1, registry schema MINOR 13); the monitor itself never emits it.

## 5. VEX derivation rules

`vex.json` is OpenVEX 0.2.0
(`@context: https://openvex.dev/ns/v0.2.0`), generated mechanically
from the advisory snapshot + the SBOM components (one statement per
ledger entry, sorted by `(vulnerability.name, product @id)`). Every
statement carries `vulnerability` (`name`; `@id` derived mechanically:
CVE → NVD URL, GHSA → GitHub advisory URL, OSV → osv.dev URL; `aliases`
and `description` copied from the ledger entry when present), `products`
(the one SBOM component the advisory's `(component, pin)` resolves to
under `(name, version)`), and `status`.

A ledger entry whose `(component, pin)` does not match exactly one SBOM
component identity is a named bundle error (65): the VEX never names a
component the SBOM does not describe.

| ledger status | VEX status | derived fields |
|---|---|---|
| `open` | `affected` | `action_statement` = the ledger `remediation` |
| `fixed-in-pin` | `not_affected` | `justification` = `vulnerable_code_not_present`; `impact_statement` names component, pin, `fixed_in` and the fixed-in-pin rule |
| `not-applicable` | `not_affected` | `justification` from the evidence-text keyword rule (§5.1); `impact_statement` = the evidence + component/pin + rule name |
| `under-investigation` | `under_investigation` | `impact_statement` names component, pin and the remediation (triage pending) |

### 5.1 The not-affected justification rule

The justification is a controlled OpenVEX vocabulary value, selected
from the advisory entry's structured `evidence` text by a fixed keyword
precedence (case-insensitive):

1. `not linked` / `not present` / `absent` / `not shipped` /
   `not included` / `outside every affected` →
   `component_not_present`;
2. `unreachable` / `not reachable` / `not in execute` / `not called` /
   `not invoked` / `not used` / `execute path` →
   `vulnerable_code_not_in_execute_path`;
3. `mitigat` / `disabled` / `patched` / `not enabled` →
   `inline_mitigations_already_exist`;
4. `cannot be controlled` / `not controllable` / `adversary` /
   `attacker` → `vulnerable_code_cannot_be_controlled_by_adversary`;
5. otherwise → `vulnerable_code_not_present`.

The `impact_statement` always carries the evidence text plus the
component, pin and rule name — never a free-text-only claim. With no
advisory entries the VEX is a valid document with `statements: []`.

## 6. Verification semantics (`compliance verify`)

(A directory or archive carrying `cra-pack.json` is a CRA
technical-documentation pack and verifies through §12.4; the rules
below are the compliance bundle's, which the pack verifier reuses.)

Verification is **strictly offline**: no network client is reachable
from the code path (no fetch, no registry, no update check; the
`compliance` verbs also skip the CLI's network-config install and store
stamp). It takes a bundle directory or a `.tar.gz` archive (extracted
to a temporary directory with regular-file/directory entries only and
path-escape refusal). Checks, in order:

1. **Manifest** — `compliance.json` exists, parses, and declares
   `compliance_bundle_schema: 1`; the typed key set is valid.
2. **Evidence digests** — every `evidence[]` entry exists, its sha256
   and byte size match the manifest bytes; the required roles are
   present (`sbom` including `sbom.cdx.json`, one each of `provenance`,
   `vex`, `advisories`, `readme`; `reproducibility` at most one).
3. **Subjects** — each subject's identity (`name`, `version`, `purl`,
   `sha256`) matches its SBOM's `metadata.component`; every SBOM is
   covered by exactly one subject; role uniqueness holds for the
   single-artifact roles (`payload`, `runtime-image`, `runtime-exe` —
   `release-asset` repeats, one subject per released part, §2.3) and
   file uniqueness holds for every subject; each subject's `.sha256`
   sidecar exists, is well-formed, and names the subject's exact digest.
4. **Provenance** — the attestation parses as in-toto Statement v1 +
   SLSA Provenance v1 with a non-empty subject set and covers every
   subject digest; its declared `provenance_source` is valid and agrees
   with the evidence entry.
5. **Advisory snapshot** — parses through `tebako-advisory`'s ledger
   validator; `source: empty` implies zero entries.
6. **VEX** — OpenVEX 0.2.0 context, version 1, required top-level
   fields; every statement's status is in `affected` /
   `not_affected` / `under_investigation` with its required fields
   (`not_affected` carries a valid OpenVEX justification and a non-empty
   `impact_statement`; `affected` carries `action_statement`;
   `under_investigation` carries `impact_statement` and no
   justification). Every product `@id` must exist among the parsed SBOM
   components (a VEX statement naming a component not in the SBOM fails
   named). The `statements[]` array must equal the mechanical derivation
   from the advisory snapshot + SBOM (any hand-edited status,
   justification, product or statement set fails), and `vex_summary`
   counts must agree. The ledger-vs-SBOM resolution rule applies too, so
   an inconsistent snapshot fails named.
7. **Reproducibility** — the reference (when `included: true`) agrees
   with the evidence entry and the file parses as JSON; `included: false`
   forbids a reproducibility evidence entry.
8. **Bundle completeness** — every regular file under the bundle root is
   either `compliance.json`, an evidence entry, a declared signature
   arm, or a declared sidecar. Symlinks and non-regular files fail.
   An unexpected extra file fails named.
9. **Signatures** — unsigned: `signed: false` requires null signer,
   an empty arms list, and no `.asc` file anywhere. Signed: `signed:
   true` requires a signer keyid, a classical arm covering
   `compliance.json`, every evidence file and every sidecar (plus a PQC
   arm for the same set when `pqc_keyid` is recorded); arm keyids must
   agree with the signer; every arm file exists and cryptographically
   verifies over its `covers` bytes against `$TEBAKO_HOME`'s
   verification keyring (`tebako_signer::verification_keyring`, the
   same trust input install uses). A missing arm, a forged/invalid
   signature, or a signature from an untrusted key fails closed.

On success the CLI prints `compliance verify: OK — <target>` with the
evidence/subject/component/VEX/signature counts. No network is used.

## 7. Exit codes and named errors

| code | name | meaning |
|-----:|------|---------|
| 0 | — | bundle produced / `OK` verified |
| 83 | `EX_TEBAKO_COMPLIANCE` | a verify finding: evidence digest/size mismatch, missing or unexpected bundle file, sidecar mismatch, SBOM/subject identity disagreement, provenance/source or coverage failure, advisory snapshot/VEX/mechanical-derivation mismatch, VEX product referencing a component not in the SBOM, `vex_summary` disagreement, reproducibility reference failure |
| 71 | `EX_TEBAKO_SIGNATURE` | signature failure: a signing key that cannot be resolved, a requested PQC arm the build cannot serve, `signed: true` with missing signer/arms/signature file, a forged/invalid signature, an untrusted signer key, or `signed: false` with signer/arms/`.asc` files present |
| 65 | `EX_TEBAKO_MANIFEST` | malformed `compliance.json` or unsupported schema version, malformed advisory ledger or provenance statement, a supplied provenance not covering the subjects, an advisory naming a component/pin absent from the SBOM, an unreadable/malformed archive, `--runtime-image`/`--runtime-exe` target missing |
| 64 | `EX_USAGE` | missing subject input, missing `--out`, occupied output directory, flag that belongs to another lane (`--closure`/`--ecosystem` without `--payload`; exe flags without `--runtime-exe`; missing `--crates`/`--version`), `--pqc-key` without `--key`, unsupported `--archive zip`, unknown option |
| 74 | `EX_TEBAKO_IO` | an input/output file cannot be read/written; `$TEBAKO_HOME` cannot be resolved |

Every error names the file, path, component, or flag at fault — never
"invalid input".

## 7a. Cross-reference: the offline advisory snapshot (spec 50)

The same advisory ledger grammar, the same `crate::compliance` mechanical
OpenVEX derivation and the same signing arms back the lighter
air-gap refresh artifact `tebako advisory bundle` →
`tebako advisory apply --offline` → `tebako advisory verify` (spec 50):
a portable ledger snapshot + OpenVEX for the installed set, with a
`--max-age` freshness window enforced by name (`EX_TEBAKO_ADVISORY`,
84). The compliance bundle stays the CRA evidence artifact; the advisory
bundle is its refresh-only sibling.

## 8. Scope and limits

- **One invocation, local inputs.** The bundle is composed from local
  artifact paths / the local payload cache and explicit local files
  (`--closure`, `--advisories`, `--provenance`, `--reproducibility`).
  Fetching artifacts or evidence from a remote release is the caller's
  step (download, then pass the paths); the verb itself performs no
  network I/O and does not consult a release API.
- **`--tag` is release context.** It is recorded and defaults the
  synthesized provenance's `release`; it does not by itself download or
  resolve release assets. A bundle needs at least one subject artifact.
- **OCI attachment collection is a separate, explicit step.** Spec 38
  §3/§13's additive OCI attachment mirrors (SBOM / provenance / VEX
  attached to a published payload's manifest digest) are listed and
  collected with `tebako oci attachments <tfs+oci://host/repo:tag> --out
  <dir>`; the collected files can then be passed to `compliance bundle`
  (`--payload`, `--provenance`, `--advisories`). The bundle verb itself
  stays strictly offline and never fetches referrers or attachments.
- **Provenance synthesis is not a release attestation.** A synthesized
  statement uses the shared in-toto/SLSA statement shape over the
  subject digests and is marked `source: synthesized` in
  `compliance.json` and the README; pass `--provenance` to include the
  release's own statement (still validated for shape and subject
  coverage).
- **VEX statements are per `(component, pin)`.** Advisories are matched
  to SBOM components by exact name and version; a mismatch is a named
  refusal, never a guessed product.
- **Signature trust is the verifier's keyring.** A signature verifies
  only against keys in the verifier's `$TEBAKO_HOME` trusted keyring
  (plus the embedded roots); the bundle carries no self-trusting key.
- **Tar archives are POSIX-regular.** `--archive` supports `tar.gz`
  only; zip is a named usage refusal.

## 9. Evidence and conformance

- `crates/tebako-cli/src/compliance.rs` — the bundle assembly, the
  mechanical VEX derivation, the deterministic packer and the strictly
  offline verifier.
- `crates/tebako-cli/tests/compliance.rs` — bundle → verify with a local
  payload fixture + advisory snapshot (affected / not_affected with
  justification / under_investigation), tamper detection, forged /
  untrusted / missing signatures, signed-claim-without-signature,
  classical + dual-mode PQC arms, runtime image/exe subjects with an
  empty VEX, the release-asset lane (§2.3: fixture release SBOMs +
  sidecars → bundle → offline verify, the sidecar anchor refusals, the
  lane exclusivity, the signed arms, the CLI `--release-assets` surface
  and the `tebako-compliance-<version>.tar.gz` archive name), optional
  reproducibility + supplied provenance, offline CLI verify with named
  exit codes, and the deterministic archive round-trip.
- `.github/workflows/lib/check-release-monoliths.rb` — the release-wiring
  net: `lib/compliance-bundle.sh` / `lib/compliance-verify.sh` /
  `lib/compliance-cli.sh` exist, `release.yml` runs them in order
  (build → sidecar upload → bundle upload → sign → offline verify →
  guard), `lib/release-counts.sh` owns the asset name and includes the
  bundle in the arithmetic, and `lib/release-guard.sh` refuses a release
  with no compliance bundle by name.
- The shared advisory model accepts `under-investigation`
  (`crates/tebako-advisory/src/model.rs`), documented in
  `docs/spec/schemas/cve-ledger.yaml` (MINOR 1) and
  `docs/spec/schemas/tpkg-registry.yaml` (MINOR 13).

## 10. The product release's compliance bundle (tebako#1390)

**Status: SHIPPED.** Every product release (`tamatebako/tebako`) carries
a compliance bundle built automatically by `release.yml`'s `finalize` job
— a default output of the release, never a manual step.

- **The asset.** `tebako-compliance-<version>.tar.gz`: the deterministic
  archive of the `--release-assets` bundle directory over the release's
  own published `.cdx.json` SBOM documents — one `release-asset` subject
  per non-installer released part (the tools, the preload shims, the
  link-unit tarballs). It is one write-once asset, with its per-asset
  `<asset>.sha256` sidecar and — on a signing-armed line — its `.asc` /
  `.pqc.asc` arms and the sidecar's, signed by the same release signing
  pass every other object gets (spec 09 §5, spec 13 §5a). The asset's
  spelling has one owner: `lib/release-counts.sh`'s
  `release_compliance_asset` (with `release_compliance_stem`), the
  release arithmetic's owner; `release_expected_parts` counts the bundle
  as one part, so its sidecar and arms ride the same totals. No monolith
  is introduced: the bundle is one content asset with its own sidecar,
  and the release-wide index stays the published asset set + per-asset
  sidecars (tebako#1323).
- **What it carries.** `compliance.json` (schema 1), the release's SBOM
  documents verbatim (`sbom.cdx.json` + `sbom.<asset>.cdx.json`), the
  synthesized in-toto/SLSA provenance statement covering every subject
  digest (`provenance_source: synthesized` — the release's SLSA build
  attestations stay the GitHub attestation service's, verified with
  `gh attestation verify`), the advisory snapshot
  (`advisories/advisory-ledger.yaml`: the valid empty ledger with
  `source: empty` until an SBOM-keyed advisory ledger exists — the
  vendored-crypto monitor's pin-keyed ledger
  (`security/seen-cve-ledger.yaml`) is keyed to upstream pin names, not
  the SBOM's crate identities, and attaching a mapped ledger is a named
  follow-up, `docs/vulnerability-process.md` §7), the mechanically
  derived OpenVEX document (`vex.json`; zero statements while the
  snapshot is empty — derived, never hand-written), the reproducibility
  record (`included: false` with its note until a spec 47
  reproducibility verdict exists for the release), `README.txt`, and the
  signature arms under `signatures/`.
- **Signing and the unsigned claim.** When the release signing plane is
  armed (`TEBAKO_RELEASE_SIGNING_ENABLED=true`) the bundle is signed
  classical + PQC through the release signing lane
  (`TEBAKO_RELEASE_SIGNING_KEY` / `TEBAKO_PQC_RELEASE_SIGNING_KEY`,
  `tebako-pkg::sign`): every evidence file, every subject sidecar and
  `compliance.json` itself. A disarmed line emits an UNSIGNED bundle
  loudly (`signed: false` — spec 09 §3 unsigned stays first-class), and
  the offline gate refuses a bundle whose signed claim disagrees with the
  plane.
- **The build step.** `lib/compliance-bundle.sh` runs in `finalize`
  after `lib/finalize.sh` (the SBOMs are anchored to the per-asset
  sidecars finalize wrote from the build legs' sha fragments) and before
  the sidecar upload and signing pass. It downloads the release's
  published `*.cdx.json` assets, copies the staged sidecars beside them,
  runs `tebako compliance bundle --release-assets <dir> --tag <TAG> --out
  compliance-work/tebako-compliance-<version> --archive tar.gz` with
  `SOURCE_DATE_EPOCH` pinned to the release's `sbom_epoch` (a re-run
  reproduces byte-identical archive bytes), and stages
  `out/tebako-compliance-<version>.tar.gz` plus
  `out/sidecars/tebako-compliance-<version>.tar.gz.sha256`.
- **The pinned tool.** `lib/compliance-cli.sh` resolves the CLI that
  composes and verifies the bundle the way `lib/sign-release.sh` pins its
  signer: the previous COMPLETE release's
  `tebako-<ver>-linux-gnu-x86_64`, sha256-verified against its own
  sidecar, whose `compliance bundle` usage advertises the
  `--release-assets` lane. While no published CLI serves the lane yet
  (its first release) the gate bootstraps loudly on THIS release's
  `tebako-<VERSION>-linux-gnu-x86_64` asset, anchored by the sidecar
  finalize wrote from the build leg's sha fragment; every later release
  pins the previous release's CLI. (The compliance verbs live in the
  `tebako` CLI, not `tebako-pkg`; the pin is the CLI asset.)
- **The offline gate.** `lib/compliance-verify.sh` runs after the
  archive and its sidecar are uploaded and signed, and before the
  completeness gate: it requires the asset and its sidecar in the release
  listing BY NAME, downloads the SERVED archive and sidecar back from the
  release, checks the served sidecar names the asset, agrees with the
  sidecar finalize staged, and that the served bytes hash to it, then
  runs `<pinned tebako> compliance verify <served archive>` — strictly
  offline (§6: no network path is linked into the verb). A
  signing-armed line requires the verified bundle to report its arms as
  verified (`signed: yes`); a disarmed line requires `signed: no`. A
  missing, drifted or tampered bundle fails the gate by name.
- **The audit by name.** `lib/release-guard.sh` fails the release audit
  when the compliance asset is absent, naming
  `tebako-compliance-<version>.tar.gz`; the completeness gate's counts
  (`lib/release-counts.sh`) include the bundle, its sidecar and its
  arms. `repair-sign.yml` inherits the same guard and counts.
- **Auditor flow** — `docs/vulnerability-process.md` §7: download the
  archive + its sidecar from the release, import the signer's public key
  into `$TEBAKO_HOME`'s trusted keyring, run `tebako compliance verify
  tebako-compliance-<version>.tar.gz`; exit 0 is OK, 83 a digest or
  consistency finding, 71 a signature failure, 65 a malformed bundle.

## 11. Wiring the factories (the release-wide recipe)

The product release is wired (§10). The runtime factories and the payload
feedstocks ship the same three moves on the existing subject lanes — no
CLI change:
`--runtime-exe <exe> --crates <crate-inventory.json> --version <ver>` +
`--runtime-image <env-image.tfs>` for a runtime leg, `--payload
<image.tfs> [--closure <closure>] [--ecosystem <e>] [--triplet <t>]` for
a payload leg.

1. **Compose** in the publish leg, after the leg's bytes are staged and
   signed (sign-then-hash) and the crate capture is extracted:

   ```
   tebako compliance bundle \
     --runtime-exe <tebako-runtime-<ver>-<lang>-<lv>-<triplet>[.exe]> \
     --crates <crate-inventory.json> --version <ver> --name <name> \
     --engine <lang> --engine-version <lv> \
     --runtime-image <tebako-runtime-<ver>-<lang>-<lv>-<triplet>.tfs> \
     --tag <tag> [--advisories <sbom-keyed-ledger.yaml>] \
     [--key-file <release-key.asc> --pqc-key-file <pqc-key.asc>] \
     --out compliance-work/<asset-stem> --archive tar.gz
   ```

   ```
   tebako compliance bundle --payload <image.tfs> [--closure <closure>] \
     [--ecosystem <gem|pypi|npm|generic>] --triplet <triplet> --tag <tag> \
     [--advisories <sbom-keyed-ledger.yaml>] \
     [--key-file <release-key.asc> --pqc-key-file <pqc-key.asc>] \
     --out compliance-work/<asset-stem> --archive tar.gz
   ```

   with `SOURCE_DATE_EPOCH` pinned to the release's epoch so a re-run is
   byte-identical. The archive lands as
   `<asset-stem>.tar.gz` (`<asset-stem>` = the factory's compliance
   asset name, e.g. `tebako-compliance-<version>-<triplet>` or
   `tebako-compliance-<version>`): the factory owns that stem in ONE
   shell function (its release arithmetic), and the publisher, the
   verifier, the counters and the structural guard read it from there.
   For per-leg tags the serial tag (§13 §4a) rides the tag segment only —
   the asset stem stays line-spelled, so write-once holds.
2. **Upload and sign**: upload the archive and its `<asset>.sha256`
   sidecar write-once before the release signing pass (the factory's
   `sign-release.sh` equivalent signs every object + sidecar exactly
   like the product release, spec 09 §5), then upload the `.asc` /
   `.pqc.asc` arms.
3. **Verify the served bytes offline** with the pinned CLI
   (`<pinned tebako> compliance verify <served archive>`, §10's
   `lib/compliance-cli.sh` pin), asserting the signed claim agrees with
   the signing plane; then let the factory's count + guard own the
   asset name so a missing, drifted or tampered bundle fails the factory
   audit by name.

The `--advisories` ledger a factory passes must be keyed to the SBOM's
component identities (name + version, §5); a ledger whose entries do not
resolve against the SBOM is a named refusal (65), never a guessed VEX.

## 12. The CRA technical-documentation pack (tebako#1424)

**Status: SHIPPED** (schema SSOT `docs/spec/schemas/cra-pack.yaml`;
writer `crates/tebako-cli/src/cra.rs`, verifier
`crates/tebako-verify/src/cra.rs`; guide
`docs/cra-compliance.md`).

CRA Annex VII asks a manufacturer for one technical-documentation file
per product, machine-readable and mapped requirement-by-requirement to
Annex I. `tebako compliance cra` turns a **verified compliance bundle**
plus a **product manifest** into that pack: a deterministic, always
signed directory that carries the six Annex VII sections, the
requirement → evidence map, the EU declaration of conformity template,
the CE-readiness checklist, the Article 14 records (§13) and the
compliance bundle itself as one embedded, digest-anchored archive.

```
tebako compliance cra --product <product.yaml> --bundle <bundle-dir-or-archive>
                      [--incidents <incidents.yaml>] [--profile <profile.yaml>]
                      (--key <keyid> | --key-file <path>)
                      [--pqc-key <keyid> | --pqc-key-file <path>]
                      --out <dir> [--archive tar.gz]
tebako compliance verify <pack-dir-or-archive>        # the same verb, pack-aware
tebako-verify compliance <pack-dir-or-archive>        # the standalone verifier
```

`--product` is the authored product manifest (schema in
`docs/spec/schemas/cra-pack.yaml` §1; reference preset
`templates/cra/product.yaml`): product identity (name, version, purl,
class, intended purpose), manufacturer (name, address, web, security
contact, authorised representative), the support period (`end_date`
must not precede the pack timestamp — a named refusal otherwise) and
the conformity-assessment route (`self-assessment` or the
`notified-body` module).

`--bundle` is the release's compliance bundle, as a directory or its
`.tar.gz` (§2.3, §10). The builder **verifies it first** through the
one bundle verifier; a bundle that fails verification is a named
refusal (the verifier's own exit code, the message prefixed
`the compliance bundle … failed verification before the pack could
embed it`), and a CRA pack passed as `--bundle` is refused by name. The
bundle is then packed deterministically (`SOURCE_DATE_EPOCH` pinned) to
`evidence/compliance-bundle.tar.gz` — the pack's single bundle
evidence artifact, re-verified offline by every verifier.

`--profile <profile.yaml>` (spec 48) is optional: the profile is
validated with the profile grammar, copied verbatim to
`evidence/profile.yaml`, and the design/development section derives the
secure-by-default configuration and jail-policy statements from it.
`--incidents <incidents.yaml>` (schema in
`docs/spec/schemas/cra-pack.yaml` §6) is optional: the Article 14
records (§13); absent, the valid empty record (`source: none`) is
emitted — never omitted, never invented.

Signing is **mandatory**: a CRA technical-documentation pack is always
signed (`--key`/`--key-file`, plus the PQC arm when the key carries its
composite subkey or `--pqc-key`/`--pqc-key-file` names one). The arms
cover `cra-pack.json`, every evidence file (the six Annex VII sections,
`README.txt`, `requirement-map.yaml`,
`eu-declaration-of-conformity.md`, `ce-readiness.yaml`, the three
Article 14 files, the embedded bundle archive and the optional profile)
— the compliance bundle's own arms stay inside the embedded archive.
Without a signing key the verb is a usage refusal (64): a pack is never
emitted unsigned.

### 12.1 The pack layout

```
<pack>/
  cra-pack.json                     the schema-versioned pack manifest
  README.txt                        summary + offline verify commands
  annex-vii/
    01-product-description.md       Annex VII section 1
    02-design-and-development.md    section 2 (security-by-design choices derived)
    03-vulnerability-handling.md    section 3 (policy pointer, Article 14 statement)
    04-sbom.md                      section 4 (SBOM pointer + digests)
    05-support-period.md            section 5 (support-period statement)
    06-conformity-assessment.md     section 6 (assessment record pointer)
  requirement-map.yaml              Annex I requirement -> evidence map
  eu-declaration-of-conformity.md   EU declaration of conformity template
  ce-readiness.yaml                 CE-readiness checklist
  article-14/
    timeline.yaml                   the 24h/72h/14d deadline record
    csaf.json                       CSAF 2.0 advisory document
    vex.json                        OpenVEX 0.2.0 incident statements
  evidence/
    compliance-bundle.tar.gz        the embedded compliance bundle
    profile.yaml                    (only with --profile)
  signatures/
    <evidence-relpath>.asc          classical detached arm
    <evidence-relpath>.pqc.asc      PQC arm (when the key serves one)
    cra-pack.json.asc (+ .pqc.asc)
```

**Determinism.** Every non-signature byte is a pure function of the
inputs and the pinned `SOURCE_DATE_EPOCH` (the `generated_at` stamp and
the embedded bundle archive): two packs built from the same inputs and
the same pinned epoch carry byte-identical sections, map, declaration,
checklist, Article 14 records, README and embedded archive (the
detached signatures carry their own creation time). `--archive tar.gz`
packs the directory deterministically with the shared packer (§2.2).

### 12.2 The Annex VII sections

Each section is rendered mechanically from the product manifest, the
embedded bundle's facts and (when supplied) the profile — nothing is
hand-written:

| # | section id | rendered from |
|---|---|---|
| 1 | `product-description` | product manifest identity + the subject table (role, name, version, file, sha256) of the embedded bundle |
| 2 | `design-and-development` | the bundle's provenance statement + source, SBOM document count + component count, signed claim + keyid, reproducibility verdict, the profile (id, digest, environment defaults, jail policy, files, CAs, anchors), and the in-process-execution / integrity statements the bundle proves |
| 3 | `vulnerability-handling` | the advisory snapshot + VEX pointers and digests (entries, statement counts), the `docs/vulnerability-process.md` policy pointer, the security contact, the Article 14 clock + timeline pointer |
| 4 | `sbom` | the bundle's SBOM documents with digests + component count |
| 5 | `support-period` | support end date, optional statement, release tag |
| 6 | `conformity-assessment` | assessment route, procedure, notified body, record pointer, and the pack's own records |

`eu-declaration-of-conformity.md` is the Annex V declaration filled
from the product manifest (product name/version, purl, manufacturer,
address, web, authorised representative, security contact, support
period, assessment route, notified body): the identity fields come from
the manifest, the signature block is the manufacturer's to complete and
sign. `ce-readiness.yaml` is the checklist — every mechanical item
(`annex-vii-sections`, `requirement-evidence-map`, `sbom`,
`vulnerability-handling-policy`, `support-period-statement`,
`conformity-assessment-route`, `eu-declaration-of-conformity`,
`article-14-timeline`, `pack-signature`) is `pass`, and the one
manufacturer-side item (`ce-marking`) is `open`.

### 12.3 The requirement → evidence map

`requirement-map.yaml` (schema `docs/spec/schemas/cra-pack.yaml` §4)
maps **every** Annex I essential requirement of Regulation (EU)
2024/2847 — Part I point 1, Part I point 2(a)–(m) and Part II points
1–8, 22 rows with tebako's stable ids `I.1`, `I.2.a` … `I.2.m`,
`II.1` … `II.8` — to the artifact and digest that proves it:

```yaml
schema_version: 1
regulation: Regulation (EU) 2024/2847 (Cyber Resilience Act), Annex I
product: {name: tebako, version: 2.8.113}
generated_at: "2026-12-31T00:00:00Z"
summary: {requirements: 22, satisfied: 10, attested: 12, not_applicable: 0}
requirements:
  - id: II.1
    annex: II
    title: Identify and document vulnerabilities and components; SBOM ...
    status: satisfied
    evidence:
      - bundle_path: sbom.cdx.json
        sha256: <64 hex>
        proves: machine-readable software bill of materials ...
      - path: annex-vii/04-sbom.md
        sha256: <64 hex>
        proves: SBOM pointer and digest record (Annex VII)
```

- `status: satisfied` — machine-verifiable evidence, a pack file
  (`path`) or a file inside the embedded bundle (`bundle_path`) with its
  sha256; the verifier re-hashes the bytes (a missing item fails named;
  a tampered digest fails named).
- `status: attested` — documentation evidence: an Annex VII section (a
  pack evidence file with its digest) carries the manufacturer's
  statement for a requirement tebako holds no mechanical artifact for.
- `status: not-applicable` — no evidence, a non-empty `note` (reserved
  for a manufacturer's own mapping; the generated map today emits none).

The map is mechanical: the SBOM rows, provenance statement, advisory
snapshot, VEX statements, reproducibility verdict (when included), the
bundle's signature arm (when signed) and the Article 14 records are the
`bundle_path` evidence; the sections, the declaration and the Article 14
files are the `path` evidence. Every Annex I id must appear exactly
once with the catalog title and its annex; the summary counts must
agree with the rows and with `cra-pack.json`.

### 12.4 Offline verification

`tebako compliance verify <target>` and `tebako-verify compliance
<target>` are pack-aware: a directory/archive holding `cra-pack.json`
verifies as a CRA pack through the same strictly offline lane (the
manifest, digest and signature rules are the shared ones, §6), while
`compliance.json` still verifies as a compliance bundle. The CRA pack
checks, in order:

1. **Manifest** — `cra-pack.json` parses, `cra_pack_schema: 1`,
   `signed: true` (a `signed: false` claim is a signature refusal),
   `sections[]` carries the six Annex VII sections.
2. **Evidence digests** — every evidence entry exists, its sha256 and
   size match; the required roles are present (6 `annex-vii`, one
   `requirement-map`, `declaration`, `ce-checklist`, `bundle`, `readme`,
   three `article14`; at most one `profile`).
3. **Sections** — every Annex VII section id from the catalog is
   present with a non-empty title; its path is an `annex-vii` evidence
   entry with the same `sha256`; no `annex-vii` evidence file sits
   outside the sections. A missing section fails named (`annex-vii
   section '<id>' (<title>) is missing from the pack`).
4. **Embedded bundle** — `bundle.path` equals the bundle evidence
   entry (digest + size), extracts safely and re-verifies through the
   one bundle verifier (§6): its digests, sidecars, provenance, VEX
   derivation and signature arms. A tampered embedded bundle fails named
   with the bundle finding.
5. **Requirement map** — parses, schema 1, product agrees; every
   Annex I catalog id appears exactly once with the catalog title and
   annex; every `satisfied`/`attested` row names ≥1 evidence row, each
   with a non-empty `proves`, whose `path` is a pack evidence entry with
   the same digest or whose `bundle_path` exists in the extracted
   bundle with the recorded digest; `not-applicable` rows carry a note
   and no evidence; the summary counts agree with the rows and with
   `cra-pack.json`.
6. **Declaration** — the declaration evidence names the product name,
   version and manufacturer recorded in `cra-pack.json`.
7. **CE-readiness checklist** — parses, schema 1, product agrees; every
   item id appears exactly once; every mechanical item is `pass` and
   only `ce-marking` may be `open`; the summary and `cra-pack.json`
   counts agree.
8. **Article 14 records** — `timeline.yaml` parses and
   `recheck_timeline` re-derives every deadline and status from the
   record's own timestamps (no wall clock); any `missed` or `late`
   deadline fails named with its `article14-<kind>-missed` code; the
   incident count agrees; `csaf.json` is CSAF 2.0 with `tracking` +
   `product_tree` and one vulnerability per incident; `vex.json` is
   OpenVEX 0.2.0 whose statements equal the mechanical derivation from
   the timeline.
9. **Signatures** — the signed claim requires a signer keyid and a
   classical arm over `cra-pack.json` and every evidence file (plus a
   PQC arm over the same set when `pqc_keyid` is recorded); arm keyids
   agree with the signer; every arm verifies cryptographically against
   the trust keyring (§6 step 9, shared implementation).
10. **Completeness** — every regular file under the pack root is
    `cra-pack.json`, an evidence entry or a declared arm; symlinks and
    undeclared files fail named.

Success prints `compliance verify: OK — CRA technical-documentation
pack <target>` with the section, requirement, CE, Article 14, embedded
bundle and arm counts. Exit classes: 83 a finding (missing section,
tampered evidence, broken map, timeline miss inside the pack, embedded
bundle finding), 71 a signature failure, 65 a malformed pack, 64 usage,
74 I/O. The builder refuses a missed Article 14 timeline with 84
(`EX_TEBAKO_ADVISORY`, §13).

### 12.5 Evidence and conformance

- `crates/tebako-cli/src/cra.rs` — the product manifest validator, the
  section/declaration/checklist renderers, the requirement-map builder
  and the pack writer (reusing the shared signing lane and the
  deterministic packer).
- `crates/tebako-verify/src/cra.rs` — the pack verifier, the Annex VII /
  Annex I / CE catalogs and the shared document shapes.
- `crates/tebako-cli/tests/cra.rs` — build → verify over a real signed
  compliance bundle; determinism; every tamper / missing case (section,
  requirement evidence, embedded bundle, declaration identity, CE item,
  timeline miss, forged and missing signature arms).
- `docs/spec/schemas/cra-pack.yaml` — the grammar card;
  `templates/cra/product.yaml` and `templates/cra/article14-incidents.yaml`
  — reference presets; `docs/cra-compliance.md` — the issuing and
  auditor guide.

## 13. Article 14 incident-reporting artifacts (tebako#1424)

**Status: SHIPPED** (model `crates/tebako-advisory/src/incident.rs`;
CLI `tebako advisory timeline` in tebako-cli; the standalone monitor
`tebako-advisory timeline`; embedded in the CRA pack §12).

Regulation (EU) 2024/2847 Article 14 applies since 11 September 2026:
an actively exploited vulnerability or a severe incident must be
reported to the CSIRT coordinator and ENISA — early warning within
**24 h**, vulnerability notification within **72 h**, final report
within **14 d**. The clock starts at the manufacturer's awareness
timestamp.

```
tebako advisory timeline --incidents <incidents.yaml> --out <dir>
                         [--as-of <rfc3339>] [--title <title>]
                         [--publisher <name>] [--namespace <iri>] [--json]
tebako-advisory timeline --incidents <incidents.yaml> --out <dir>
                         [--as-of <rfc3339>] [--title <title>]
                         [--publisher <name>] [--namespace <iri>]
```

The authored incident document (`incidents.yaml`, schema in
`docs/spec/schemas/cra-pack.yaml` §6; reference preset
`templates/cra/article14-incidents.yaml`) lists one record per incident:
`id`, `title`, optional `cve` + `severity`, `affected_products`
(product, version, optional purl), `awareness_at`, and the optional
delivery stamps `early_warning_at` / `notification_at` /
`final_report_at` (plus optional description, remediation, reported_to).
Validation fails closed: a missing/unknown schema version, a malformed
awareness or delivery timestamp, a delivery stamped *before* awareness,
an empty product list or a duplicate id is a named refusal (65).

The command emits three deterministic artifacts into `<dir>` (the
timestamp is `--as-of`, default the pinned `SOURCE_DATE_EPOCH` or the
wall clock):

- `timeline.yaml` — `schema_version: 1`, the regulation, the as-of
  `generated_at`, `source: declared`, the declared `clock`, and per
  incident its `deadlines[]`: `kind` (`early-warning` /
  `notification` / `final-report`), `within` (`24h` / `72h` / `14d`),
  the `deadline` (awareness + the clock seconds, RFC 3339 UTC),
  `delivered_at`, and `status`:
  - `met` — delivered at or before the deadline;
  - `late` — delivered after the deadline;
  - `pending` — not delivered, deadline still ahead (as of `generated_at`);
  - `missed` — not delivered, deadline passed.
- `csaf.json` — a CSAF 2.0 document (`document.csaf_version: "2.0"`,
  `category: csaf_security_advisory`, tracking, publisher from the
  manufacturer, product tree of the affected products, one
  vulnerability per incident with its CVE when known, product status
  `known_affected`, remediation and severity threat). No incidents =
  a valid document with no `vulnerabilities`.
- `vex.json` — an OpenVEX 0.2.0 document: one `affected` statement per
  (incident carrying a CVE × affected product), the remediation as the
  `action_statement`, sorted by (CVE, product id). No incidents =
  `statements: []`.

**A missed timeline is a named failure.** Each `missed` or `late`
deadline yields a finding `article14-early-warning-missed`,
`article14-notification-missed` or `article14-final-report-missed`
(incident id, kind, deadline, detail). `tebako advisory timeline`
prints the artifacts, then exits **84** (`EX_TEBAKO_ADVISORY`) with the
findings named — the record of the miss is kept as evidence.
`tebako compliance cra --incidents` applies the same check at the pack
timestamp and **refuses to emit a pack** carrying a missed deadline
(exit 84, the findings named); a pack whose timeline record is later
found missed/late fails `compliance verify` named (83).

Offline re-verification never consults a wall clock:
`tebako_advisory::recheck_timeline` recomputes every deadline
(`awareness_at` + the declared clock) and every status (from
`delivered_at` and the record's own `generated_at`) and refuses any
disagreement; `timeline_findings` then refuses any missed/late row. The
CRA pack verifier runs both on `article-14/timeline.yaml` (§12.4 step
8).

**The clock feeds the policy gate.** The CRA pack verifier counts the
Article 14 deadline rows it re-verified (`CraPackSummary.timeline_deadlines`
/ `timeline_open`), and `tebako-verify policy` (spec 53 §5) gates on those
counts: `--require-timeline-closed` demands a timeline whose every row is
`met`, `--max-timeline-open <n>` bounds the open (`pending` / `late` /
`missed`) rows. The counts flow from this one re-verification — the
policy summary never reads `article-14/timeline.yaml` a second time.
