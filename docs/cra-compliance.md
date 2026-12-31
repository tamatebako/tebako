# The CRA compliance guide — issuing and auditing a tebako evidence pack

The EU Cyber Resilience Act (Regulation (EU) 2024/2847) is the hard 2027
clock for every software manufacturer shipping into the Union:
**vulnerability and incident reporting (Article 14) applies since
11 September 2026**, and **everything else — Annex I essential
requirements, Annex VII technical documentation, the SBOM, conformity
assessment, CE marking and the EU declaration of conformity — applies
from 11 December 2027**, including to products already on the market.

tebako answers this with two artifacts in one lane:

- **the compliance bundle** (spec 45 §1–§11) — the per-release, offline
  verifiable evidence: SBOM, provenance, advisory snapshot, OpenVEX,
  signature arms;
- **the CRA technical-documentation pack** (spec 45 §12–§13,
  `tebako compliance cra`) — the Annex VII file built from a verified
  compliance bundle plus a product manifest: the six Annex VII sections,
  a machine-readable Annex I **requirement → evidence map**, the filled
  EU declaration of conformity template, the CE-readiness checklist, the
  Article 14 records, and the bundle itself embedded as one digest-bound
  archive.

This guide has two halves: what the **issuing side** (manufacturer /
release engineer) does, and what the **auditor side** (market
surveillance, notified body, customer) does. Every command is offline
unless stated otherwise; every failure is named.

---

## Part A — the issuing side

### 1. Build the release's compliance bundle

Every release already carries one (spec 45 §10): the deterministic
`tebako-compliance-<version>.tar.gz` composed from the release's
published `*.cdx.json` SBOMs and their `.sha256` sidecars, signed with
the release signing key. If you are issuing for a factory or feedstock
without the automatic step, compose it explicitly (spec 45 §11):

```
tebako compliance bundle --release-assets <dir-with-cdx-and-sidecars> \
       --tag v2.8.113 --out compliance-work/tebako-compliance-2.8.113 --archive tar.gz \
       --key-file <release-key.asc>
```

The pack builder **verifies the bundle before it embeds it** — a bundle
with a broken digest, a missing sidecar or a signature that does not
verify against your `$TEBAKO_HOME` trusted keyring is a named refusal.
(Signing your own bundle with `--key-file` registers the signer's public
half into your keyring, so the builder's verify passes in the same home.)

### 2. Write the product manifest

Copy `templates/cra/product.yaml` to `cra/product.yaml` and fill it in
(grammar: `docs/spec/schemas/cra-pack.yaml` §1):

- `product`: `name`, `version`, optional `purl`, `description`,
  `intended_purpose`, `class` (`default` / `important` / `critical`);
- `manufacturer`: `name`, optional `address` / `web`, the **security
  contact** (the Annex I Part II point 6 contact), optional
  `authorised_representative`;
- `support`: the support-period `end_date` (YYYY-MM-DD; must not be in
  the past at pack time) and an optional statement;
- `conformity`: `assessment` (`self-assessment` or `notified-body`),
  optional `procedure`, `notified_body` (required for `notified-body`)
  and a `record` pointer.

### 3. Record Article 14 incidents as they happen

Article 14 applies now (since 11 September 2026): the clock starts at
`awareness_at` — early warning within **24 h**, notification within
**72 h**, final report within **14 d**. Keep one
`cra/article14-incidents.yaml` (template:
`templates/cra/article14-incidents.yaml`, grammar:
`docs/spec/schemas/cra-pack.yaml` §6) and record each delivery stamp
when the report is sent:

```
tebako advisory timeline --incidents cra/article14-incidents.yaml \
       --out article14-check/ --as-of "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
       --publisher "Ribose Inc." --namespace "https://www.ribose.com"
```

It writes `timeline.yaml` (the 24h/72h/14d deadline record),
`csaf.json` (CSAF 2.0) and `vex.json` (OpenVEX 0.2.0) into `--out`. A
missed or late deadline is a **named failure** —
`article14-early-warning-missed`, `article14-notification-missed` or
`article14-final-report-missed` — and the command exits **84**
(`EX_TEBAKO_ADVISORY`) while keeping the artifacts as the record of the
miss. Run it as a periodic check (`--as-of` defaults to
`SOURCE_DATE_EPOCH` or the wall clock): an undelivered deadline past its
window fails without any incident needing to be edited.

The same `--incidents` file is embedded in the pack at the next pack
issue (step 4): the builder evaluates the clock at the pack timestamp
and **refuses to emit a pack carrying a missed deadline** (exit 84).
Without `--incidents` the pack carries the valid empty record
(`source: none`) — never omitted, never invented.

### 4. Issue the pack

```
export SOURCE_DATE_EPOCH=<the release's sbom epoch>   # determinism
tebako compliance cra --product cra/product.yaml \
       --bundle tebako-compliance-2.8.113.tar.gz \
       [--incidents cra/article14-incidents.yaml] \
       [--profile <the release's profile.yaml>] \
       --key-file <release-key.asc> [--pqc-key-file <pqc-key.asc>] \
       --out cra-work/cra-pack-2.8.113 --archive tar.gz
```

Output: `cra-work/cra-pack-2.8.113/` and `cra-work/cra-pack-2.8.113.tar.gz`:

```
cra-pack.json                     the pack manifest (cra_pack_schema: 1)
README.txt                        summary + offline verify commands
annex-vii/01…06-*.md              the six Annex VII sections
requirement-map.yaml              Annex I requirement → evidence map (22 rows)
eu-declaration-of-conformity.md   EU declaration of conformity template, filled
ce-readiness.yaml                 CE-readiness checklist
article-14/{timeline.yaml,csaf.json,vex.json}
evidence/compliance-bundle.tar.gz the embedded compliance bundle
evidence/profile.yaml             (only with --profile)
signatures/…                      detached classical (+ PQC) arms
```

The pack is **always signed** (no `--key`/`--key-file` is a usage
refusal, exit 64). Every evidence file and `cra-pack.json` carry a
detached arm.

What the pack derives, mechanically, from the bundle (and the optional
profile):

- **section 1** — the product identity and the released-part digests
  from the bundle subjects;
- **section 2** — build provenance source, SBOM count/components, signed
  claim + keyid, reproducibility verdict, the profile's environment
  defaults and jail policy (security-by-design choices), and the
  in-process-execution / integrity statements;
- **section 3** — the advisory snapshot + VEX pointers and digests, the
  `docs/vulnerability-process.md` policy pointer, the security contact
  and the Article 14 statement;
- **section 4** — the SBOM documents and their digests;
- **section 5** — the support-period statement;
- **section 6** — the conformity-assessment route and record pointer.

The **requirement map** names, for each of the 22 Annex I essential
requirements (`I.1`, `I.2.a`–`I.2.m`, `II.1`–`II.8`), the artifact and
sha256 proving it — either a pack file (`path`) or a file inside the
embedded bundle (`bundle_path`), plus what it proves:

- `satisfied` — machine-verifiable evidence (e.g. the SBOM, the
  provenance statement, the advisory snapshot, the VEX, a reproducibility
  verdict, the bundle's signature arm, the Article 14 record);
- `attested` — a documentation statement in an Annex VII section (a pack
  evidence file with its digest) for a requirement tebako holds no
  mechanical artifact for (access control, data minimisation,
  availability, logging, …);
- `not-applicable` — no evidence, a note explaining why (reserved for a
  manufacturer's own mapping; the generated map emits none).

### 5. Publish the pack with the release

Upload `cra-pack-<version>.tar.gz` and its coreutils sidecar
`cra-pack-<version>.tar.gz.sha256` beside the release assets, then sign
both with the release signing pass (`.asc` / `.pqc.asc`). The pack
digest to publish on the release is the archive sha256 (the `compliance
cra` summary prints it: `archive … (sha256 …)`). The release's own
`tebako compliance verify` gate accepts the pack archive unchanged.

---

## Part B — the auditor side

### 1. Obtain and anchor the pack

Download `cra-pack-<version>.tar.gz` and its `<asset>.sha256` sidecar
from the release page, check the sidecar:

```
sha256sum -c cra-pack-<version>.tar.gz.sha256
```

Import the signer's public key into a fresh `$TEBAKO_HOME`:

```
TEBAKO_HOME=/tmp/audit tebako keys import <signer-public-key.asc>
```

### 2. Verify offline

```
TEBAKO_HOME=/tmp/audit tebako compliance verify cra-pack-<version>.tar.gz
```

or with the standalone verifier (no store, no network):

```
tebako-verify compliance cra-pack-<version>.tar.gz --anchors <signer-public-key.asc>
```

Exit `0` prints `compliance verify: OK — CRA technical-documentation
pack …` with the counts: Annex VII sections, Annex I requirements
(satisfied / attested / not applicable), CE items (open), Article 14
incidents, the embedded compliance bundle's subjects, components and
arms, and the pack's signature arms verified.

The verifier re-derives every claim from the pack's own bytes — no wall
clock, no network:

- every evidence digest and size;
- the six Annex VII sections (a missing one fails named);
- the embedded compliance bundle is extracted and re-verified through
  the one bundle verifier (spec 45 §6): digests, sidecars, provenance,
  VEX derivation, arms;
- every requirement row names an artifact that exists and re-hashes to
  the recorded digest (pack file or embedded-bundle file);
- the declaration names the product name, version and manufacturer;
- the CE checklist items and counts;
- the Article 14 timeline record recomputes from its own timestamps; a
  missed or late deadline fails with `article14-…-missed`;
- every signature arm verifies against your keyring (the signer's key
  must be trusted, `--anchors` or `tebako keys import`).

A tampered pack fails named:

| what you changed | exit | named finding |
|---|---:|---|
| an Annex VII section / any evidence file | 83 | `pack evidence file '<path>' digest mismatch` |
| a removed evidence file | 83 | `pack evidence file '<path>' is missing from the pack` |
| a removed Annex VII section entry | 83 | `annex-vii section '<id>' (<title>) is missing from the pack` |
| a requirement evidence row pointing at a non-evidence file | 83 | `requirement <id> evidence '<path>' is not a pack evidence file` |
| a requirement evidence digest | 83 | `requirement <id> evidence '<path>' digest … disagrees` / `digest mismatch` |
| a requirement removed from the map | 83 | `Annex I requirement '<id>' (<title>) is not mapped to any evidence` |
| the embedded compliance bundle (any byte) | 83/71 | `embedded compliance bundle '<path>': <bundle finding>` |
| the declaration identity | 83 | `<declaration> does not name the <what> '<value>'` |
| a requirement-map / CE summary count | 83 | `… summary (…) disagrees with the … rows` |
| an Article 14 missed/late deadline | 83 | `article14-<kind>-missed: incident …` |
| a missing or forged signature arm | 71 | `signature '<arm>' … is missing` / `invalid` / `untrusted` |
| a file added to the pack | 83 | `unexpected file '<rel>' in the CRA pack` |
| a malformed manifest / map / checklist / timeline | 65 | the parse error with the file named |

### 3. Read the pack

- **`cra-pack.json`** — the manifest: identity, the six section
  records, the requirement-map / declaration / CE / Article 14 pointers,
  the embedded bundle record, the evidence table, the signature arms.
- **`annex-vii/01…06`** — the Annex VII technical documentation, written
  from the manifest and the bundle's facts (nothing hand-written).
- **`requirement-map.yaml`** — for each Annex I requirement: `status`,
  the evidence rows (`path`/`bundle_path` + `sha256` + `proves`). Rows
  marked `attested` rely on the named Annex VII section: the evidence is
  the manufacturer's statement, and the auditor reads the section;
  `satisfied` rows resolve to machine-verifiable bundle artifacts.
- **`eu-declaration-of-conformity.md`** — the Annex V declaration with
  the identity fields filled from the product manifest; the signature
  block is the manufacturer's to complete and sign. The pack does not
  replace the signed declaration or the CE marking.
- **`ce-readiness.yaml`** — every mechanical item `pass`, and the
  manufacturer-side item (`ce-marking`) `open` by design.
- **`article-14/`** — the 24h/72h/14d clock record (`timeline.yaml`),
  the CSAF 2.0 document (`csaf.json`) and the OpenVEX document
  (`vex.json`) for the incidents declared at pack time.
- **`evidence/compliance-bundle.tar.gz`** — the release's compliance
  bundle (verify it on its own too: `tebako compliance verify` on the
  extracted directory). The released artifact bytes are served by the
  release and match the recorded subject digests.
- **`evidence/profile.yaml`** — the configuration profile, when the
  pack was issued with one (the secure-by-default / jail-policy
  evidence).

### 4. What the pack is not

- It does not carry the released artifact bytes — the bundle records the
  subject digests; download the artifacts from the release and check
  them.
- It does not sign the EU declaration of conformity — the manufacturer
  signs it and affixes the CE marking.
- It does not replace a conformity-assessment procedure (self-assessment
  or a notified body): it records the route in section 6 and the
  declaration.

---

## Where things live

| piece | location |
|---|---|
| The CRA technical-documentation pack spec | `docs/spec/45-compliance-bundle.md` §12–§13 |
| The grammar card | `docs/spec/schemas/cra-pack.yaml` |
| The pack builder + CLI | `crates/tebako-cli/src/cra.rs` (`tebako compliance cra`) |
| The pack verifier | `crates/tebako-verify/src/cra.rs` (`tebako compliance verify` / `tebako-verify compliance`) |
| The Article 14 clock + records | `crates/tebako-advisory/src/incident.rs` (`tebako advisory timeline`, `tebako-advisory timeline`) |
| Templates | `templates/cra/product.yaml`, `templates/cra/article14-incidents.yaml` |
| The compliance bundle (embedded evidence) | spec 45 §1–§11, `docs/vulnerability-process.md` §7 |
| The vulnerability-handling policy | `docs/vulnerability-process.md` |
| The profile (optional secure-by-default evidence) | spec 48, `docs/airgap-govt.md` |
