# 47 — Durable verification evidence: signed verdicts

**Status: SHIPPED** (the verdict schema, the offline verifier and the
release-asset resolution are in tebako-cli; §8 names what stays
workflow-side). Owner: `crates/tebako-cli/src/evidence.rs`; the record
schema is `docs/spec/schemas/verdict.yaml`.

## 1. The property

A verification claim is only as durable as the evidence behind it. A
GitHub Actions run id is not evidence: Actions runs expire, and both the
reproducibility refresh and the paper evidence inventory already observed
`HTTP 404` for historical run ids, leaving the claim unverifiable after
retention.

A **verdict** is the durable replacement: a signed, schema-versioned
JSON record one verification run publishes as a write-once artifact —
either a release asset of the tagged release it verifies, or an
append-only git record. It names what was verified (subject and
digests), what ran (inputs), what the run concluded (result and per-check
rows), what files back the claim (evidence names and sha256 digests), and
how it is signed (classical `.asc` and PQC `.pqc.asc` arms).

Two rules make a verdict usable as public evidence:

1. **Citation.** A public page cites the verdict's immutable artifact URL
   plus its sha256 digest (and the code/release tag), never a CI run id as
   its primary evidence. A run URL, when shown, is secondary only and its
   absence must never break the page.
2. **Offline verifiability.** Any reader with the verdict, its evidence
   files and the trusted keyring can recheck every claim with
   `tebako audit evidence verify` — no network, no Actions API.

```
tebako audit evidence verify <verdict-file-or-dir | release-ref | url> [--json]
```

## 2. The verdict document

One UTF-8 JSON object; the grammar is `docs/spec/schemas/verdict.yaml`
(schema 1). `schema_version` is `1` forever — extensions add keys, never
retype or rename one; readers ignore unknown keys.

| field | required | meaning |
|---|---|---|
| `schema_version` | yes | integer `1`; any other value is named |
| `kind` | yes | `reproducibility` \| `package-path` \| `jail-conformance` \| `compliance-scan` \| `benchmark` |
| `id` | yes | stable identifier, `[A-Za-z0-9._-]+` (unique per run) |
| `created_at` | yes | RFC 3339 UTC, `YYYY-MM-DDTHH:MM:SSZ` |
| `subject` | yes | non-empty list of `{kind, ref, commit?, sha256?}` rows |
| `inputs` | yes | `runner`, `toolchain`, `os`, `triplet`, `tebako_version`, `source_commit` |
| `result` | yes | `status` (`pass`\|`fail`\|`inconclusive`) + `checks` rows |
| `evidence` | yes | list of `{name, sha256}` — files backing the verdict |
| `signature` | yes | `signed` claim + optional `classical` and `pqc` arm metadata |

**Subject rows.** `kind` is `release`, `tag` or `artifact`.

- `release` — `ref` is the release reference (e.g.
  `tfs:github:tamatebako/tebako:v2.0.0`); `commit` is optional.
- `tag` — `ref` is the tag name; `commit` (40 or 64 hex) is required.
- `artifact` — `ref` is a bare artifact file name and `sha256` (64 hex) is
  required.

**Inputs.** All six keys are required non-empty strings; `source_commit`
is a 40- or 64-hex commit digest. The runner and toolchain identity make
the run reproducible even long after the CI logs are gone.

**Result.** Each `checks[]` row carries `name`, `status`
(`pass`\|`fail`\|`skip`), `detail` and an optional `digest` (64 hex) of
its captured output/artifact. A `result.status` of `pass` alongside any
`fail` check row is refused as `result-inconsistent`.

**Evidence.** Each row names a bare file name (no path separators, not
`.`/`..`) and its sha256 digest. Duplicate names are refused.

**Signature arms.** `signature.signed` is the writer's claim.
`signature.classical` and `signature.pqc` each carry `asc` (bare file
name; defaults to `<verdict-file-name>.asc` and `<verdict-file-name>.pqc.asc`)
and an optional `keyid` (16 hex, the PRIMARY signer keyid per spec 09
§9's primary-vs-subkey rule). An arm declared with a `keyid` must match
the signer that actually verifies.

Example:

```json
{
  "schema_version": 1,
  "kind": "reproducibility",
  "id": "repro-2026-12-28-v2.0.0",
  "created_at": "2026-12-28T00:00:00Z",
  "subject": [
    {"kind": "release", "ref": "tfs:github:tamatebako/tebako:v2.0.0",
     "commit": "0123456789abcdef0123456789abcdef01234567"},
    {"kind": "tag", "ref": "v2.0.0",
     "commit": "0123456789abcdef0123456789abcdef01234567"},
    {"kind": "artifact", "ref": "tebako-2.8.111-x86_64-linux.tfs",
     "sha256": "<64 hex>"}
  ],
  "inputs": {
    "runner": "github-actions ubuntu-24.04",
    "toolchain": "rust 1.88 + ruby 3.4.2",
    "os": "linux",
    "triplet": "x86_64-linux",
    "tebako_version": "2.8.111",
    "source_commit": "0123456789abcdef0123456789abcdef01234567"
  },
  "result": {
    "status": "pass",
    "checks": [
      {"name": "reproducible-press", "status": "pass",
       "detail": "image bytes match the reference build", "digest": "<64 hex>"}
    ]
  },
  "evidence": [{"name": "repro-log.txt", "sha256": "<64 hex>"}],
  "signature": {
    "signed": true,
    "classical": {"asc": "repro.verdict.json.asc"},
    "pqc": {"asc": "repro.verdict.json.pqc.asc"}
  }
}
```

## 3. Verification (`tebako audit evidence verify`)

### 3.1 Inputs

| input | resolution |
|---|---|
| `<file>` | one verdict file; evidence, signatures and an optional `<file>.sha256` sidecar are read from its parent directory |
| `<dir>` | every regular file named `verdict.json` or `*.verdict.json`, sorted bytewise; each is verified with evidence in the same directory |
| `tfs:github:<owner>/<repo>:<tag>#<asset>` (also `tfs:gitlab:`, `tfs+github://…`, `tfs+gitlab://…`) | the release asset `<asset>` from the tag's release download directory |
| `https://…/<asset>` | the verdict asset at an HTTPS URL; a `?sha256=<hex>` pin is honored |
| `file:///…` | a local file or directory (air-gapped mirrors); a `?sha256=<hex>` pin is honored |
| `http://127.…` | loopback HTTP only (the test seam) |

A service reference must select the verdict asset with `#<artifact>`; a
reference without it is the named usage error `release-ref-needs-artifact`
(64). `TEBAKO_EVIDENCE_MIRROR=<mirror>` redirects a service reference's
download directory to `<mirror>/<tag>[/downloads]` (a `file://` mirror
lets tests and air-gapped hosts exercise the release path with no
network). OCI and git references carry no per-asset sidecar directory and
are refused by name (`release-ref-unsupported`).

### 3.2 Remote assets

A remote verdict asset requires its **per-asset** `<asset>.sha256` sidecar
(`<64 hex>  <asset>`; a `*` binary marker is accepted; a sidecar naming a
different asset is malformed). The asset's sha256 must match both the
sidecar and any `?sha256=` pin. A monolith `SHA256SUMS` is never
consulted. The signature arms are fetched at the declared `asc` names (or
the `<asset>.asc` / `<asset>.pqc.asc` defaults when the file exists), and
each declared evidence file is fetched from the same directory and hashed.
The evidence files' sidecars are not required: the verdict's own signed
digest list is their anchor.

Local verdict files optionally carry a `<verdict-file>.sha256` sidecar;
when present it must match the verdict bytes.

### 3.3 Checks (all fail-closed)

1. **Schema.** The document parses as JSON and validates against §2.
   Malformed JSON, a missing required field, a wrong type, an unknown
   kind, a schema-version mismatch, an inconsistent result and unsafe
   names are named findings in the manifest class (65).
2. **Evidence digests.** Every declared evidence file must exist beside
   the verdict (or in the release directory) and hash to its declared
   sha256. Missing is `evidence-missing` and tampered is
   `evidence-digest-mismatch` — both the evidence class (83).
3. **Subject consistency.** An artifact subject's local file, when
   present beside the verdict, must hash to the declared sha256
   (`subject-digest-mismatch`, 83); the same name appearing in `subject`
   and `evidence` with two digests is `subject-evidence-mismatch` (83). A
   subject artifact whose file is absent is not an error — it is a
   reference to bytes elsewhere.
4. **Signature arms.** Both arms are verified whenever declared or
   present on disk / in the release directory, against the trusted
   keyring (`$TEBAKO_HOME/keyring/trusted.pgp` + the pinned trust store +
   the embedded roots, built by `tebako-signer`).
   - `Trusted` → the arm is `trusted`, recorded with the resolved PRIMARY
     keyid; a declared `keyid` must match (`signature-keyid-mismatch`,
     71).
   - `Untrusted` → `signature-untrusted` (72), naming the keyid and the
     remedy (`tebako keys import`).
   - `Invalid` → `signature-invalid` (71).
   - A declared arm whose file is missing → `signature-missing` (71).
   - `signature.signed: true` with no verified or present arm →
     `signature-missing` (71).
   - `signature.signed: false` with no signature arm is accepted
     (unsigned is first-class) with a warning on stderr naming
     `TEBAKO_REQUIRE_SIGNED=1`.
   - `TEBAKO_REQUIRE_SIGNED=1` with no verified arm → `unsigned-refused`
     (71).

### 3.4 Output

Human output on success opens with `OK: <n> verdict(s) verified` and
prints, per verdict, its kind, id, result, subject summary, the evidence
and check counts, and the verified arms (with their keyids).

`--json` prints one `audit_evidence_schema: 1` document on stdout (the
version banner moves to stderr):

```json
{
  "audit_evidence_schema": 1,
  "target": "<the argument as given>",
  "verified": 1,
  "verdicts": [
    {
      "path": "...", "source": "local|release|url", "sidecar": "verified|absent",
      "id": "...", "kind": "...", "created_at": "...", "result": "pass",
      "inputs": {"runner": "...", "toolchain": "...", "os": "...",
                 "triplet": "...", "tebako_version": "...", "source_commit": "..."},
      "subject": [{"kind": "...", "ref": "...", "commit": null, "sha256": null}],
      "evidence": [{"name": "...", "sha256": "...", "state": "verified"}],
      "checks": [{"name": "...", "status": "...", "detail": "...", "digest": null}],
      "signature": {
        "signed": true, "state": "signed|unsigned",
        "classical": {"asc": "...", "state": "trusted", "keyid": "..."} | null,
        "pqc": {"asc": "...", "state": "trusted", "keyid": "..."} | null
      }
    }
  ]
}
```

Every listed key is always present; unavailable scalars are `null` and an
absent arm is `null`.

## 4. Durable storage

A verdict is published write-once, with per-asset sidecars (no monolith
checksum file):

```
<verdict>.json                 the verdict record
<verdict>.json.sha256          its digest anchor
<verdict>.json.asc             classical detached signature (spec 09 §5)
<verdict>.json.pqc.asc         composite PQC signature (spec 09 §5b, dual-signed releases)
<evidence-file>...             every file the verdict's evidence list names
```

Two storage locations are normative:

1. **Release assets (preferred for tagged releases).** The verification
   workflow uploads the verdict and its evidence files to the tagged
   release's assets (write-once, never overwritten; a re-run produces a
   new verdict id). The release tag is the immutable anchor: the stable
   citation is
   `https://github.com/tamatebako/tebako/releases/download/<tag>/<verdict>.json`
   plus its sha256 digest.
2. **Append-only git records.** Where no release exists yet (or for
   continuous scans), the verdict is committed under an append-only
   evidence path in `tamatebako/versions` or the owning package repo.
   The commit that adds the file and the file's sha256 are the citation.

The signer's public key must be trusted by the reader (embedded root, a
keyring import, or a pinned trust entry). Keys rotate by the successor
ceremony (spec 09), never by silent keyring edits.

## 5. Workflow guidance (normative)

These rules bind the verification workflows in this and the sibling
repos (the product repo ships the verifier, this spec, and the workflow
helpers `.github/workflows/lib/verdict-emit.py` + `verdict-publish.sh`
its own verification workflows use):

- Every verification run — reproducibility refresh, package-path
  acceptance, jail conformance, compliance scan, benchmark — writes its
  verdict JSON (schema above) and signs it with
  `tebako sign --no-sums <verdict>.json` (which emits the `.asc`, plus
  `.pqc.asc` on a dual-mode/second key; `--no-sums` keeps the no-monolith
  rule).
- The workflow uploads the verdict, its `.sha256` sidecar and the
  signature arms as release assets for the tagged release, beside the
  evidence files the verdict lists. No aggregate `SHA256SUMS` is written
  in its place. The sidecar is
  `sha256sum <verdict>.json > <verdict>.json.sha256` (coreutils form;
  the `<64 hex>  <verdict>.json` grammar §3.2).
- A page/refresh generator reads verdicts through the durable locations
  (§4), cites the immutable artifact URL + digest + code/release tag, and
  **fails the refresh** when a cited verdict is unreachable, fails
  `tebako audit evidence verify`, or is unsigned where the page claims a
  signed verdict. The Actions API and run ids are never the primary
  evidence source.
- `tebako audit evidence verify` is deliberately read-only and offline
  (no store stamp, no network config install, no network for local
  inputs) — safe to run on an archived evidence bundle on a clean host.

The writer side of a verdict is a plain JSON file plus the existing
`tebako sign` lane; no dedicated `emit`/`sign` subcommand ships in this
slice (a workflow that wants tooling-assembled records can write the JSON
directly from its runner).

## 6. Exit codes

| code | name | meaning |
|-----:|------|---------|
| 0 | — | every verdict verified (`OK` summary; `audit_evidence_schema: 1` with `--json`) |
| 64 | `EX_USAGE` | unknown subcommand/option, missing/extra target, release reference without `#artifact` |
| 65 | `EX_TEBAKO_MANIFEST` | malformed JSON, missing/wrong-typed field, schema-version mismatch, unknown kind, `result-inconsistent`, duplicate/unsafe evidence or signature path |
| 71 | `EX_TEBAKO_SIGNATURE` | invalid signature arm, missing declared arm, `signed: true` with no valid arm, declared keyid mismatch, unsigned under `TEBAKO_REQUIRE_SIGNED=1` |
| 72 | `EX_TEBAKO_TRUST` | signer not in the trusted keyring; keyring build failure |
| 74 | `EX_TEBAKO_IO` | verdict target/file unreadable or missing, no verdicts in directory, transport failure |
| 83 | `EX_TEBAKO_EVIDENCE` | evidence missing/tampered, subject digest mismatch or subject/evidence conflict, sidecar missing/malformed/mismatched, reference digest pin mismatch |

`EX_TEBAKO_EVIDENCE` is the next free code above the replay class (spec
44 §5); the constant lives in `tpkg::EX_TEBAKO_EVIDENCE` and the exit
table row is spec 06 §4.

Every message names the path, the finding token and the remedy — never
"invalid input".

## 7. The auditor's walk

1. Fetch the verdict asset named on the page, plus its `.sha256` sidecar
   and `.asc` / `.pqc.asc` siblings (and the evidence files it lists).
2. Run `tebako audit evidence verify <verdict>.json` (or pass the release
   reference `tfs:github:<owner>/<repo>:<tag>#<verdict>.json`). Local
   verification uses the files in `<verdict>`'s directory; a release
   reference validates the per-asset sidecar first.
3. Confirm the output says `OK` and names the expected kind, id and
   subject, and that the signature arms show `trusted` with the expected
   keyids against a trusted keyring.
4. Compare the printed digest/sidecar with the digest cited by the page;
   the pair (immutable URL, sha256) is the durable citation.

## 8. What this spec does not own

- The reproducibility block a `reproducibility` verdict may carry and
  the reproduction report a third party checks it with — spec 52 owns
  those (`tebako verify-reproduce`, `tebako-verify reproduce`); this
  spec's reader ignores the block (additive key) and its evidence rules
  apply unchanged.

- The signature mechanism, keyring and trust store — spec 09 owns those;
  this spec names where a verdict's arms are checked.
- The verification runs themselves and their workflows' task definitions
  — this spec states the verdict contract and the publication/citation
  rules; sibling-repo workflow edits are follow-ups.
- The site/paper generators (`build-reproducibility.mjs`, the paper
  evidence inventory) — they consume the verdict assets and fail on an
  unreachable/unsigned cited verdict per §5.
- Verdict coalescing or archival retention: write-once assets and
  append-only git records are retained by their host; every verdict id is
  distinct.
