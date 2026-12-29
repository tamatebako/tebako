# Commons governance — community feedstocks, review, takedown and conduct

tebako's commons is a **curated federation**, not a service: any org (or
anyone) can publish a payload from its own repository, a catalog is a
registry of registries whose `packages:` rows the resolver chases one
bounded hop (spec 04 §2a), and no central server, default registry or
search chain exists by design. This page is the admission lane and the
governance around it, written before third-party publication opens
(tebako#1380): how a community feedstock is provisioned, reviewed and
indexed; how abuse is reported and handled; the takedown/quarantine
service window with the registry row verbs and VEX propagation; the
conduct policy; and the executable takedown exercise that proves the
resolver's behaviour.

Normative references: [spec 04](spec/04-references-and-registry.md) §2
(row states, signed status declarations, resolver rules, takedown policy
notes, VEX coupling) and §2a (the registry-of-registries chase), [spec
13](spec/13-factories-and-releases.md) §9 (the feedstock model), [spec
37](spec/37-registry-book.md) (registry book, origin binding, official
seed), [spec 41](spec/41-registry-transparency.md) (the append-only head
log and signed index mirror), [spec 09](spec/09-trust-and-signing.md)
(signing and trust), [spec 45](spec/45-compliance-bundle.md) (the
compliance bundle and mechanical VEX). Companion pages:
[docs/vulnerability-process.md](vulnerability-process.md) (SBOM → CVE
scanning), [docs/registry-transparency.md](registry-transparency.md)
(the log and index mirror), and
[docs/registry-witness-custody.md](registry-witness-custody.md).

## 1. The commons model in one page

- **One payload, one feedstock.** A feedstock is a git repo owning one
  package's recipe, patches, manifest templates, CI and release line
  (spec 13 §9, the conda-forge model). Its releases host its own `.tfs`
  payload artifacts, their per-asset `.sha256` sidecars and its own
  `tpkg-registry.yaml`. Nothing is hosted centrally.
- **One catalog is a registry of registries.** A catalog document carries
  `packages:` rows, each pointing at one feedstock's registry
  (`registry: tfs:<service>:<owner>/<repo>`). A lookup that misses in a
  registered registry chases each row exactly one hop (spec 04 §2a);
  hop failures are soft and named; the chase never loops.
- **The aggregate is generated, never hand-edited.** The official
  registry is CI-flowed from each feedstock's authored `tpkg-registry.yaml`
  with parity asserted per row (spec 37 §6). Publication of a new version
  or a status change IS the registry pull request's merge.
- **Trust is anchored per artifact.** Every artifact verifies against its
  own row's `sha256` pin (or `?sha256=` / `.sha256` sidecar) and its own
  `signature:` block at fetch/install — never per run (spec 09). A
  registry's head `signing:` block makes every `yanked`/`quarantined` row
  carry a `status_signature`; an unsigned status row on a signed registry
  fails closed (`UnsignedStatusRow`, exit 70).
- **Nothing is deleted.** A takedown is a new revision of the row (a
  signed `status:` declaration); the registry log records the snapshot
  and its head chain (spec 41), and the witness countersignation slot
  keeps the log append-only across orgs. Release assets and tags remain
  immutable — a fix ships as a new version line.

## 2. Community feedstock onboarding checklist

Written so an outside author can open a feedstock and publish without
us. The template is the feedstock layout proven by the existing
`tebako-packages` repositories (spec 13 §9); a third party mirrors it in
their own org.

### Step 0 — Decide what you are publishing

- Payload **name** (the installable command/name), kind (`app`,
  `toolkit`, `data`), upstream source URL + `sha256` and license.
- Platforms (a per-triplet matrix for native extensions; `universal` for
  pure-language payloads) and the payload's `runtime_requirement`
  (`>= 3.3, < 5.0` for pure-language payloads; an ABI line such as
  `~> 3.3.0` for native-extension payloads).
- Whether the payload needs host access: declare it honestly in the
  payload manifest (`provides.capabilities.host`, spec 08 §4). A payload
  that needs no host access declares none.

### Step 1 — Provision the feedstock from the template

One repo per package, laid out like the feedstock template:

```text
<org>/<package>/                  # the feedstock repo
  Tebakofile                      # upstream url+sha256, build system, deps,
                                  # platforms, exclude — the press recipe
  patches/                        # per-version patch sets (if any)
  manifests/                      # payload manifest templates
  .github/workflows/              # per-triplet build, boot smoke, release
  tpkg-registry.yaml              # this feedstock's authored registry (default-branch root)
  README.md                       # what the payload is, its license, its jail request
```

- `tebako init [dir]` detects a project and writes a commented
  `Tebakofile`; edit it, then press the same file (`tebako press --recipe
  Tebakofile`, spec 13 §9a).
- Tag lines follow the feedstock grammar: `<upstream-version>`, with a
  packaging revision only for a re-release of the same upstream
  (`1.3.2-2`).

### Step 2 — Build the payloads

```sh
tebako press --recipe Tebakofile -o out/          # per monitored platform leg
tebako inspect out/<payload>.tfs --verify         # manifest, provides, digest
tebako sbom out/<payload>.tfs                     # the SBOM of record (spec 15 §8)
```

- One payload per `(version × platform)`; the default image format is
  limnifs (spec 20) — no `--format` pin is needed; `--format dwarfs` is
  an explicit opt-in only.
- Each release carries the payload artifacts, each with its per-asset
  `<asset>.sha256` sidecar, and the feedstock's `tpkg-registry.yaml`. No
  aggregate `SHA256SUMS` / `manifest.json` monolith is published
  (tebako#1323).
- Boot-smoke every leg under the agent-sandbox profile (spec 08 §2.2,
  `docs/agent-substrate.md`): the payload must read its declared inputs
  and nothing else.

### Step 3 — Sign the artifacts

Signing is opt-in in the protocol and unsigned stays first-class, but a
community feedstock should sign:

```sh
tebako keys import <public-key.asc>               # consumers trust the signer
tebako sign out/<payload>.tfs                     # detached .asc per asset (+ .pqc.asc on a dual-mode key)
```

Declare the signature arm on the registry row (`signature: {keyid, asc}`
— spec 09 §5); a registry with a head `signing:` block must also sign
every `yanked`/`quarantined` row's canonical status payload
(`status_signature`, spec 04 §2). Consumers enforcing signatures
(`TEBAKO_REQUIRE_SIGNED=1`) then fail closed on an unsigned row.

### Step 4 — Author the feedstock's registry document

`tpkg-registry.yaml` at the repo root (schema version 1; mirrors only
resolution-relevant fields, spec 03 §4 tier 3):

```yaml
schema_version: 1
payloads:
  - name: hello
    kind: toolkit
    versions:
      - version: 1.0.0
        platforms: universal
        release: {ref: tfs:github:<org>/hello:1.0.0}
        signature: {keyid: "<keyid>", asc: "hello-1.0.0-macos-arm64.tfs.asc"}
        entrypoints: [hello]
    default: 1.0.0
```

Validated locally before releasing (all client-side gates):

```sh
tebako registry validate tpkg-registry.yaml
tebako inspect out/<payload>.tfs --verify
tebako registry doctor tfs:github:<org>/hello     # proves the host serves each artifact
```

### Step 5 — Index it in a catalog (the aggregate)

- Add one `packages:` row to a catalog registry you control (or the
  community index whose reviewers admit rows):

  ```yaml
  schema_version: 1
  packages:
    - name: hello
      kind: toolkit
      summary: GNU hello
      registry: tfs:github:<org>/hello
  ```

- A user registers the catalog once — `tebako add-registry
  tfs:github:<catalog-org>/index` — and `tebako install hello` resolves
  through the chase (spec 04 §2a); `add-registry` probes the chase and
  reports `N feedstock registries, M payload rows`.
- For the official aggregate, the row is CI-flowed from the feedstock's
  registry with parity asserted (spec 37 §6); the merge is the
  publication event. A signed static index mirror is optional and built
  by CI (`tebako registry index build <registry>... --out <dir>`, spec
  41 §10) — the client verifies it offline, and a mirror can never
  suppress a signed yank (`MirrorYankSuppressed`).

### Step 6 — Open the admission review

Open a pull request against the catalog (or your own org's index) with:

- [ ] the feedstock repo URL, payload name, upstream license and source
  pin;
- [ ] the release tag, artifact list with `.sha256` sidecars, and the
  declared `signature:` arm;
- [ ] the SBOM of record (`*.cdx.json` or `tebako sbom` output);
- [ ] the jail profile the payload was boot-smoked under (declared
  host capabilities, no undeclared host access);
- [ ] `tebako registry validate` and `tebako registry doctor --full`
  output;
- [ ] confirmation the feedstock CI builds, signs and releases per
  platform line.

A reviewer verifies the automated gates and the checklist, then merges
(publication). Rejection is a named comment on the unmet item; the
author re-submits on the same feedstock.

## 3. Abuse and malware review

### 3.1 Intake

Report suspected abuse or malware in a payload or feedstock to the
catalog/index maintainers (a public issue for non-sensitive reports, or
the org's private security contact for an active exploitation or a
credential leak). A report names: the payload `name@version`, the
artifact digest, what was observed (a command, a host path touched, a
network peer, a malicious file), and the evidence (logs, journal lines).

### 3.2 Triage

1. **Acknowledge** the report within the takedown SLA (§4.1).
2. **Assess the evidence** — verify the artifact digest against the
   registry row and sidecar; inspect the payload's manifest, SBOM and
   journal evidence; reproduce the reported behaviour in a jailed
   profile (the agent-sandbox profile, `docs/agent-substrate.md`).
3. **Contain first when the report is critical or actively exploited**
   — set `status: quarantined` on the affected row(s) (§4.2).
4. **Decide**:
   - **Malicious or corrupt bytes** → set `status: yanked` with a
     `reason`, one or more advisory ids (`advisories:`) and a
     `replacement:` (the healthy version to move to); publish the
     advisory entry so the VEX reflects the row (§4.3).
   - **False positive / disputed** → remove the status fields (a new
     active revision, signed the same way) and record the reason for the
     clearing in the advisory/issue thread.
   - **Upstream fix needed** → keep `quarantined` while the feedstock
     maintainer re-presses a fixed version; then yank the bad row with
     the fixed version as `replacement`.
5. **Notify** the feedstock maintainer, the reporter, and (for a yank)
   the catalog consumers through the advisory channel.
6. **Record** the outcome in the advisory ledger; the registry log keeps
   both states (§4.4).

### 3.3 Reviewing a new feedstock

Automated gates before a catalog admission merge: `tebako registry
validate`; `tebako inspect --verify` on every artifact; the SBOM scan of
[docs/vulnerability-process.md](vulnerability-process.md); the boot
smoke under the agent-sandbox profile; the signed-row checks of spec 04
§2. The human review is the §2 Step 6 checklist.

## 4. Takedown and quarantine — the SLA and the mechanics

### 4.1 Service window

The suggested operator SLA (documented policy, not enforced by code;
spec 04 §2's policy notes):

| severity | acknowledge | contain | complete |
|---|---|---|---|
| critical / actively exploited | within 24 hours | `status: quarantined` on the affected row(s) within 24 hours of the report | `status: yanked` with `reason`, `advisories` and `replacement` within 72 hours |
| high (plausible harm, not exploited) | next business day | `quarantined` if the risk warrants | `yanked` or cleared alongside the fix |
| ordinary report | next review cycle | — | cleared or yanked in the ordinary line |

Release assets remain immutable: a takedown is a row-state change, never
an asset edit; a fixed payload ships as a new version line.

### 4.2 The row verbs (what a takedown edits)

The row state lives in the feedstock's authored `tpkg-registry.yaml`
(and flows to the aggregate by CI):

| row state | authoring shape | meaning | resolver behaviour |
|---|---|---|---|
| `active` | no status fields | the published row | normal selection |
| `quarantined` | `status: quarantined`, `reason:` (required) | withheld while investigating | skipped in favour of a healthy alternative (journaled `event=yank-skip`); the only matching row refuses by name `QuarantinedPayload` (exit 69) |
| `yanked` | `status: yanked`, `reason:` + `advisories:` (both required), optional `replacement:` | a signed, advisory-backed takedown | skipped for a healthy alternative; the only matching row refuses by name `YankedPayload` (exit 69) naming the reason, advisories and replacement; `TEBAKO_ALLOW_YANKED=1` is the loud, journaled forensic bypass |
| `withdrawn` | `status: withdrawn` (the legacy tombstone; `tebako registry retire <registry-file> <name>@<version>` writes it) | a lighter single-row withdrawal | refuses by name `WithdrawnPayload` (exit 69); never bypassed |

Optional status fields: `replacement:` (must name a declared, active
version or parse as a reference), `effective:` (a calendar date),
`advisories:` (unique ids). On a registry carrying a head `signing:`
block, every `yanked`/`quarantined` row MUST carry a `status_signature:`
over the canonical status payload (spec 04 §2); an unsigned one fails
closed (exit 70), a bad signature exits 71, an untrusted key exits 72.
`tebako registry validate` is the producer gate for every rule above.

How to apply a takedown:

1. Edit the row in the feedstock repo's `tpkg-registry.yaml`:
   `status: quarantined` (or `yanked` with `reason`, `advisories`,
   `replacement`, `effective`).
2. If the registry has a head `signing:` block, sign the canonical
   status payload with the head key and add `status_signature:{keyid,
   sig}`.
3. Commit / open the registry pull request; merge (the publication
   event). The registry log's next snapshot records the row and its
   state (spec 41), and the aggregate re-renders by CI.
4. Consumers propagate within the registry cache TTL (24 h);
   `tebako update-registries` / `tebako bundle` refresh immediately. A
   mirror can only serve the old bytes until its next refresh — the
   signed row plus the log make the suppression visible.
5. Rollback / appeal is a new revision of the same row (`status:
   active` or the status fields removed), signed the same way and
   journaled. Nothing is deleted, so the audit trail keeps both states.

The `tebako registry snapshot` / `registry log verify` chain is the
completeness record: deleting a row outright (`registry retire --force`)
lowers the row count and trips the mass-yank alarm (`exit 80`), naming
the head pair whose count fell.

### 4.3 VEX propagation

A yanked/quarantined row's advisory ids and status feed the shared
advisory model (`tebako-advisory`, spec 04 §2's VEX coupling):

- `status_advisory_entries` emits one `AdvisoryEntry` per advisory id
  (a `quarantined` row with none emits the synthetic id
  `tebako-status:<payload>@<version>`), with `component` = payload,
  `pin` = version, status `yanked`/`quarantined`, `evidence` = the row's
  `reason`, `fixed_in` = the `replacement` when present, and a
  deterministic `remediation` action;
- `vex_json` renders the machine-readable VEX-shaped document
  (`tebako_vex_schema: 1`, schema card
  [docs/spec/schemas/vex.yaml](spec/schemas/vex.yaml), OpenVEX 0.2.0
  context): `yanked`/`quarantined` map to `affected`, `open` to
  `affected`, `fixed-in-pin` to `fixed`, `not-applicable` to
  `not_affected`; `justification` carries the reason and
  `action_statement` the remediation;
- the compliance bundle's OpenVEX derivation (spec 45 §5) and the
  advisory ledger consume the same model — one owner, so the registry
  resolver and the VEX agree. A full compliance-bundle status-row
  integration remains a named follow-up (spec 04 §2).

### 4.4 The audit trail

Every takedown leaves the same evidence a release does: the registry
document's new row state (signed), the registry log head over the new
snapshot (spec 41), the witness countersignature where a witness is
configured ([docs/registry-witness-custody.md](registry-witness-custody.md)),
the advisory entry and its VEX statement (§4.3), and the journaled
consumer behaviour (`event=yank-refused`, `event=yank-skip`,
`event=yank-bypass`, `event=yank-installed-warning`).

## 5. Conduct policy

**Scope.** This policy applies to every space the commons touches: the
feedstock and catalog repositories (issues, pull requests, reviews,
commits, release notes), registries and catalogs, and any community
channel the maintainers run.

**Expected behaviour.** Be respectful and constructive; assume good
faith; keep reviews about the payload, the evidence and the user;
credit others' work; disclose conflicts of interest; respect
licenses and upstream project rules; keep security reports in the
security channel (§3.1).

**Unacceptable behaviour.** Harassment, intimidation and personal
attacks; discriminatory or sexualized language or imagery; publishing
others' private information; deliberate malicious payloads, deceptive
artifacts, typosquatting or impersonation; sustained disruption or
spam; retaliation against a reporter or reviewer.

**Reporting.** Send a conduct report to the catalog/index maintainers
(through the organisation's private maintainer contact for sensitive
reports). Reports are handled confidentially by the maintainers
reviewing the incident; the reporter is told the outcome.

**Enforcement.** The maintainers may take any action they judge
appropriate, proportionate to the incident and its history: a private
warning, a request to amend or remove content, quarantine or removal
of a feedstock from the catalog (following §4), temporary or permanent
participation limits, and escalation to the hosting platform where the
behaviour violates its terms. Malicious payloads are always handled as
a security takedown (§3.2, §4) — the conduct process never delays
containment.

## 6. The takedown exercise (executable)

The exercise is checked in as
`crates/tebako-cli/tests/registry_yank.rs::takedown_exercise_quarantined_row_is_a_named_error_and_vex_reflects_it`
and runs in the workspace sweep on every CI leg:

```sh
cargo test -p tebako-cli --test registry_yank takedown_exercise
```

It builds a `file://` mirror with a two-version app registry, then:

1. **Quarantine a synthetic row** — rewrites version `1.1`'s row with
   `status: quarantined`, a reason, `advisories: [CVE-2026-13800]`,
   `replacement: 1.0`, `effective: 2026-12-29`; `tebako registry
   validate` accepts it (exit 0).
2. **Default resolution skips the quarantined row** for the healthy
   `1.0` and journals `event=yank-skip payload=app version=1.1
   status=quarantined`.
3. **The exact pin is the named resolver error** — the library call
   returns exit class 69 and the message contains `QuarantinedPayload`,
   the reason, the advisory and `replacement: 1.0`; the CLI binary
   `tebako install app@1.1` exits 69 with the same named error (no
   panic); nothing is cached (`payloads/app/1.1.tfs` absent).
4. **VEX reflects it** — the parsed row's `status_advisory_entries` is
   one `AdvisoryEntry` (`CVE-2026-13800`, component `app`, pin `1.1`,
   status `quarantined`, evidence = reason, `fixed_in` = `1.0`), and
   `vex_json` emits `tebako_vex_schema: 1` with one statement:
   `status: affected`, `tebako_status: quarantined`,
   `vulnerability.name: CVE-2026-13800`, `products[0].component: app`,
   `pin: 1.1`, `fixed_in: 1.0`, `justification` = the reason, and an
   `action_statement` naming the quarantine and the replacement.
5. **Rollback / appeal restores service** — rewriting the row active
   again lets `tebako install app@1.1` succeed; the journal keeps both
   states.

The signed-registry path (a `status_signature` required on a head-signed
registry, an unsigned one refused 70, a tampered reason refused 71) is
pinned by the neighbouring tests in the same file
(`signed_status_row_verifies_and_tampering_fails_closed`,
`unsigned_status_row_on_a_signed_registry_is_refused`,
`registry_validate_reports_bad_status_rows_by_name`), and the yank /
quarantine selection rules of spec 04 §2 by `tebako-resolve`'s
registry tests and `crates/tebako-shim/src/runtime.rs`.
