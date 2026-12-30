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
                          | --runtime-exe <exe> --crates <capture.json> --version <ver>)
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
inventory, `--runtime-image` is the runtime env-image lane, and
`--runtime-exe` (with `--crates`, `--version`, optional `--name`,
`--engine`, `--engine-version`) is the build-time crate-capture lane.
At least one subject input is required; multiple subjects may be
combined (payload + runtime image + runtime exe), one SBOM document per
subject. `--tag` / `--release` record the release context and supply the
synthesized provenance statement's `release` (default `local`).

## 2. Bundle layout

```
<bundle>/
  compliance.json                     the schema-versioned manifest (below)
  sbom.cdx.json                       primary subject CycloneDX 1.6 SBOM
  sbom.runtime-image.cdx.json         extra SBOM per non-primary subject
  sbom.runtime-exe.cdx.json           (only when that subject is present)
  provenance.intoto.json              in-toto Statement v1 / SLSA Provenance v1
  advisories/
    advisory-ledger.yaml              advisory ledger snapshot (or empty ledger)
  vex.json                            OpenVEX 0.2.0 document
  reproducibility.json                optional (only with --reproducibility)
  README.txt                          exact offline verify commands + honesty notes
  signatures/
    <evidence-relpath>.asc            classical detached signature (when signed)
    <evidence-relpath>.pqc.asc        PQC arm (when the key carries one)
    <subject-basename>.sha256         per-subject sha256 sidecar (always)
    <subject-basename>.sha256.asc     signature over the sidecar (when signed)
```

The primary subject in input order (`--payload`, then `--runtime-image`,
then `--runtime-exe`) owns `sbom.cdx.json`; additional subjects own
`sbom.<role>.cdx.json`. The advisory snapshot is always present: when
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
`runtime-exe`), `name`, `version`, `purl`, `sha256` (the subject
artifact's digest), `kind` (SBOM property or null), `triplet` (SBOM
property or null), `file` (subject basename), `sbom` (the SBOM evidence
path covering it), `sidecar` (`signatures/<file>.sha256`).

**`evidence[]` entry**: `path` (safe relative path), `role` (`sbom` \|
`provenance` \| `vex` \| `advisories` \| `readme` \| `reproducibility`),
`sha256`, `size`, and `source` where it applies (`provenance`:
`synthesized`/`supplied`; `advisories`: `supplied`/`empty`;
`reproducibility`: `supplied`).

**`signatures.arms[]` entry**: `path` (under `signatures/`), `arm`
(`classical` \| `pqc`), `keyid`, `covers` (a bundle-relative file: an
evidence path, `compliance.json`, or a sidecar path).

**`signatures.sidecars[]` entry**: `path`, `artifact` (the subject
basename), `sha256`; the file content is the one-line
`<sha256>  <artifact>` sha256sum spelling.

`provenance.intoto.json` is the existing publish statement shape
(`crate::provenance`: in-toto Statement v1 with the SLSA Provenance v1
predicate): when `--provenance <statement.json>` is supplied it is
validated (shape + coverage of every subject digest) and copied
verbatim, with source `supplied`; otherwise the statement is synthesized
from the subject inputs with source `synthesized` (never claimed as a
release attestation). `reproducibility.json` is copied verbatim from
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
   covered by exactly one subject; role/file uniqueness holds; each
   subject's `.sha256` sidecar exists, is well-formed, and names the
   subject's exact digest.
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
  empty VEX, optional reproducibility + supplied provenance, offline CLI
  verify with named exit codes, and the deterministic archive round-trip.
- The shared advisory model accepts `under-investigation`
  (`crates/tebako-advisory/src/model.rs`), documented in
  `docs/spec/schemas/cve-ledger.yaml` (MINOR 1) and
  `docs/spec/schemas/tpkg-registry.yaml` (MINOR 13).
