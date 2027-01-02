# Spec 04 — References and registries (L3)

Normative specification of how payloads are named, located, and listed.
Status: syntax LOCKED (multi-artifact + repo/release-class rules locked
2026-07-26); resolver + registry listing + `tebako install` SHIPPED
(roadmap 07/28.1); `tebako publish` SHIPPED (roadmap 41 — GitHub
releases + file:// mirrors; the GitLab/Bitbucket write legs and the
brew/install.sh channels remain PLANNED); the registry-of-registries
chase SHIPPED (tebako#1100 — `packages:` rows resolve one bounded hop,
§2a); the row states `active|withdrawn|quarantined|yanked` with signed
status declarations and status-aware resolution SHIPPED (registry MINOR
13, tebako#1353 — the offline-bundle verify/install consumer check and
the compliance-bundle VEX wiring remain follow-ups, §2).

## 1. The reference syntax (MECE, no default service)

One scheme family; the adapter is explicit in the scheme, never inferred:

```
SERVICE adapters (the service's ARTIFACT storage — never the git tree):
  tfs:github:owner/repo:version[#artifact]   → GitHub releases API
  tfs:gitlab:owner/repo:version[#artifact]   → GitLab releases/packages API
  tfs:bb:owner/repo:version[#artifact]       → Bitbucket downloads API

PROTOCOL adapters:
  tfs+git://host/owner/repo.git@<ref>#<path-in-repo>
      (the GIT SOURCE — any host incl. github/gitlab/bitbucket, LFS-aware;
       #path selects the file when a repo holds many images; optional when
       the repo IS the registry)
  tfs+https://cdn.example.com/tool.tfs → verbatim fetch

LOCAL:
  file:///opt/images/tool.tfs

DIGEST PIN (any class, query form — never clashes with #artifact/#path):
  ...?sha256=<hex>
```

**Repo vs releases is a class distinction, never a flag.** The git tree
is addressed ONLY by `tfs+git:`; release artifacts ONLY by
`tfs:<service>:`. Both are supported by design — a service form never
means "the repo", a git form never means "the release".

**Multi-artifact releases (locked — no magic):**

- `#artifact-name` selects one artifact within the release (same `#`
  convention as `#path-in-repo`).
- No `#`: the candidate class is `.tfs` images. Exactly ONE candidate →
  used (there is no choice to guess). ZERO → `AssetNotFound`. MORE THAN
  ONE → `AmbiguousAssets` naming every candidate so the user re-runs
  with `#name`. The adapter NEVER auto-picks by host triplet — platform
  selection is the registry's declarative job (§2).

**Dispatch rule** (deterministic, exactly one home per reference):

| scheme | adapter |
|--------|---------|
| `tfs:github:` / `tfs:gitlab:` / `tfs:bb:` | that service's releases API |
| `tfs+github://` / `tfs+gitlab://` (spec 37 §4) | that host's releases API (GHE / self-hosted) |
| `tfs+git:` | git protocol adapter |
| `tfs+oci://` (spec 38 §2) | the OCI Distribution registry |
| `tfs+https:` (or bare http(s)) | http fetch |
| `file://` | local file |
| `tfs+bb://` / `tfs+bitbucket://` (Data Center) | the named `UnsupportedService` refusal — never a guess |
| `tfs+git+ssh://` | the named `SshTransportUnsupported` refusal |
| anything else | **named error listing the classes** |

There is **NO default service or namespace** anywhere: every reference is
fully explicit. (Superseded forms — `tfs://github.com/owner/repo:version`
and any host-inferred shorthand — are rejected, never guessed.)

Manifest `requires` entries (spec 03) resolve through `{ref, constraint,
mount}`.

## 2. The registry (developer-hosted, zero central infrastructure)

A **registry** is ANY git host repo carrying `tpkg-registry.yaml`. The
git host's releases ARE the storage — no server to run.

**Registry resolution (locked):** `tfs:<service>:owner/repo` (no version)
resolves the registry file from the repo's DEFAULT-BRANCH ROOT; the
pinned-immutable form
`tfs:<service>:owner/repo:version#tpkg-registry.yaml` reads it as a
release artifact (versioned with its payloads); `tfs+git://…#path` reads
it from any git ref/path. No other locations, no search, no fallback
chain — exactly one location per form. The default-branch form's
TRANSPORT is a build-shape-and-credential selection, never a runtime
fallback chain (tebako#980): with the `git` feature on and the read
anonymous, the fetch rides the git protocol (push-fresh — refs move
atomically at push, the raw-CDN staleness that rules out
raw.githubusercontent.com does not exist — and spends no
api.github.com budget, the 60 req/h wall that shared-egress machines
hit); credentialed reads and the git-less bootstrap keep the service
contents API (the authed budget is high and private registries answer
nowhere else). The contents API inlines at most 1 MB; a larger registry
(the public aggregate crossed that line on 2026-12-13) is read through
the same service's blob API — as fresh as the inline bytes, up to
100 MB, and only on the API's own host. An empty answer is a named
refusal, never a registry document (tebako#1245).

```yaml
schema_version: 1
payloads:
  - name: metanorma
    kind: app
    versions:
      - version: 1.2.3
        platforms:                    # per-triplet for native-ext apps;
          x86_64-linux-gnu:           # "universal" for pure-language
            artifact: metanorma-1.2.3-linux-gnu-x86_64.tfs
            sha256: "…"
          aarch64-macos:
            artifact: metanorma-1.2.3-macos-arm64.tfs
            sha256: "…"
        release: {ref: tfs:github:metanorma/metanorma:1.2.3}
        signature: {keyid: "…", asc: "…"}        # opt-in
        runtime_requirement: {engine: ruby, constraint: "~> 3.3.0"}
        entrypoints: [metanorma]
    default: 1.2.3
```

- **Mirrors on the row (additive, shipped 2026-10-22; registry MINOR 10):**
  a version entry, or one of its per-triplet `platforms` entries, may carry
  `mirrors:` — an ordered list of ordinary references naming other places
  that serve the SAME bytes. The row's `sha256` remains the only anchor:
  the primary is tried first, each mirror afterwards, and every attempt is
  verified against that pin, so a mirror can only serve the same bytes or
  fail by name. The anchor is computed ONCE from the primary (the registry
  pin, else the primary's own `?sha256=`): a mirror's own ref never
  replaces or weakens it. A single-locator row that fails keeps its own
  error class and wording; a chain that is exhausted fails with every
  attempted locator listed, carrying the most specific refusal class (a
  trust mismatch outranks plain unavailability). This does not soften the
  locked rule above: a REFERENCE still names exactly one location and
  there is still no resolver-side search; the list lives in the document
  the publisher authored, and it is read only after the primary fails.
  `tebako registry validate` names a mirror list on a `universal` row with
  no pin, a list on a per-triplet row at the version level, an empty list,
  and a mirror whose reference does not parse, as producer-gate
  violations.
- **Unknown platform keys (reader tolerance, tebako#1496):** a
  `platforms:` map may name a triplet this CLI does not know (a registry
  published by a newer tebako after a platform was added). The reader
  skips that entry (its value is not parsed) and keeps the known rows
  and the rest of the registry — one unfamiliar row never fails the
  whole registry parse. A version whose platforms this CLI knows none
  of parses with an empty map, and the resolver's no-eligible-platform
  named refusal applies at select time (spec 05 §5).
- The registry MIRRORS only resolution-relevant fields (spec 03 §4 tier 3)
  — the dispatcher resolves without downloading every payload.
- **The mirror's `runtime_requirement.abi` rule (additive, 2026-10-07,
  tebako#440):** the abi is per-triplet by construction, so a version
  entry's mirrored requirement carries `abi` only when one value holds
  for the WHOLE entry (a `universal` row or a single-platform per-triplet
  row). A multi-platform per-triplet entry omits it — one platform's abi
  on an entry serving every triplet is wrong for every platform but one.
  The authoritative per-platform abi always lives in each slice's
  embedded manifest; dispatch reads it there, never from the mirror.
  `tebako registry validate` names a multi-platform row's `abi` a
  producer-gate violation (2026-10-08) — the reader stays lenient so
  already-published registries keep resolving.
- **The per-triplet runtime `abi` line (additive, registry MINOR 11,
  tebako#1047):** a `platforms[<triplet>]` entry of a `kind: runtime`
  row may carry `abi:` — the platform line THAT row's artifact was
  built against (`arm64-darwin-24`), stamped by the factory from its
  own manifest at publish (SSOT flows from the factory; the registry
  renderer never hand-writes it). This is the runtime-side half of the
  abi contract: the payload's `runtime_requirement.abi` says what it
  needs, the runtime row's `platforms[<triplet>].abi` says what the
  artifact IS, and the download pick excludes a non-matching row BEFORE
  any byte moves (spec 05 §5). An absent key is unknown, never excluded
  — pre-MINOR-11 rows stay eligible and the post-download check remains
  the backstop; a `platforms: universal` row carries no per-triplet
  entries, so the filter cannot evaluate there either. Present but empty
  is a named producer-gate violation.
- **The variant dimension (additive, 2026-10-09, tebako#557; spec 28
  §2–§3):** a version entry carries EITHER the shorthand above
  (top-level `platforms:` + `runtime_requirement:` — exactly the
  single-variant form) OR `variants:` — a list of
  `{runtime_requirement, platforms}` arms, one per
  (runtime_requirement × platforms) build of the same version — never
  both. Each variant is keyed by its requirement alone (the variant id
  derives, spec 28 §2); a duplicate key inside one version, both forms
  at once, or a `default_variant:` (payload level) naming no variant of
  the default version are named registry validation errors. With no
  selector in force, resolution picks the declared `default_variant`,
  else the variant whose requirement's line is newest (spec 28 §4 rule
  1). Pre-variant readers see a variants-only entry as a version with
  no top-level `platforms:` and refuse it loudly — a clean break, never
  a mis-resolution.
- **The per-row shard `release.ref` (additive, 2026-10-07,
  tebako#711):** a `platforms[<triplet>]` entry may carry its own
  `release: {ref: …}` naming the shard release tag serving THAT row's
  bytes. A version line that unions rows from several per-platform shard
  tags (the runtime factory's shape) cannot name the serving tag at the
  version level — the row carries it. The same grammar discipline as the
  version-level ref under per-triplet platforms applies (no `#artifact`,
  no `?sha256=` pin, a service release); MINOR-6 readers prefer the
  row's ref over the version-level one, pre-MINOR-6 readers ignore the
  key (the version-level ref must then name a tag serving every row —
  the pre-shard shape).
- **The head `signing:` block (additive, 2026-10-07, tebako#617):** the
  registry's signing-key self-description (spec 09 §9.1) —
  `key:` (armored OpenPGP public key), `fingerprint:` (the key's own
  primary, 40 hex), optional `url:` (https cross-check). `tebako
  add-registry` verifies the block against its own key, then TOFU-pins
  it (prompt, or `--expect-fingerprint` unattended); pre-MINOR-7 readers
  ignore the block.
- **The head `advisories:` block (additive, 2026-12-20, schema MINOR 12,
  tebako#1273):** machine-visible advisory evidence beside the registry
  rows — `advisories.schema_version: 1` plus `entries:`, each carrying
  the canonical CVE/OSV/GHSA `id` (+ optional `aliases`), `component`,
  `pin`, `severity`, `status` (`open` / `fixed-in-pin` /
  `not-applicable` / `under-investigation`; schema MINOR 13 adds the last
  for compliance-bundle snapshots, spec 45), optional `fixed_in`, `remediation`, optional
  `evidence` (required for `not-applicable`), optional `summary` and
  `references`. The same entry shape is the in-repo seen-CVE ledger's
  record (`docs/spec/schemas/cve-ledger.yaml`), produced by the
  vendored-crypto CVE monitor (`tebako-advisory`, docs/
  vulnerability-process.md §6). The block is EVIDENCE ONLY and **never
  gates resolution**: an `open` advisory changes nothing about which row
  resolves or installs; pre-MINOR-12 readers ignore the block as an
  unknown key. `Registry::from_yaml` / `tebako registry validate`
  validate its shape (schema version, non-empty fields, evidence for
  `not-applicable`, `fixed_in` for `fixed-in-pin`, unique
  `(component, id)`); a torn block is a named producer-gate error.
  Publishing factories may mirror the monitor's `advisories:` fragment
  into their `tpkg-registry.yaml` and release shards — consumers flow
  the evidence verbatim; it is never a resolution input.
- **Row states: `status: active | withdrawn | quarantined | yanked`
  (additive, 2026-12-28, registry MINOR 13, tebako#1353):** a version
  row carries an optional `status:` (absence = `active`) plus the
  status fields `reason`, `advisories` (advisory ids), `replacement`
  (a version of the same payload — validated to name a declared, active
  version — or a spec 04 §1 reference), `effective` (`YYYY-MM-DD`,
  informational), and an inline `status_signature`.
  - **Append-only semantics.** A row never disappears to say "gone":
    a later revision of the same version row supersedes or removes the
    status (`status: active` or the field dropped), the git history and
    the spec 41 log/snapshot keep every state forever, and deleting a
    row outright stays the `registry retire --force` mass-yank alarm
    (spec 41 §6). The vocabulary is one: `status:` has exactly these
    four recognized values; unknown values parse and are inert
    (forward tolerance). A revision landing in a consumer's registry
    cache propagates under the dispatch cache's 24 h TTL (`tebako
    update-registries` forces it); a mirror cannot suppress a yank
    silently because the row is signed (below) and the spec 41 log
    proves the row set only grew.
  - **Required fields (producer gate, exit 65).** `status: yanked`
    requires a non-empty single-line `reason` and a non-empty
    `advisories` list (`YankedRequiresReason` /
    `YankedRequiresAdvisories`); `status: quarantined` requires `reason`
    (`QuarantinedRequiresReason`); the legacy `status: withdrawn`
    tombstone keeps its pre-MINOR-13 shape (reason optional) so
    published tombstones and `tebako registry retire` keep reading.
    Advisory ids carry no whitespace/comma and are unique; `effective`
    must be a real calendar date; `replacement` must name a declared,
    active version (else `ReplacementNotDeclared` /
    `ReplacementInactive` / `ReplacementSelf`) or parse as a reference
    (`ReplacementInvalid`); status fields on an active row are
    `StatusFieldsOnActiveRow`. `Registry::from_yaml` and `tebako
    registry validate` enforce all of these.
  - **Signed status declarations.** On a registry carrying a head
    `signing:` block (spec 09 §9.1), every `yanked` and `quarantined`
    row MUST carry `status_signature: {keyid, sig}` — the detached
    OpenPGP signature by the registry's head key over the canonical
    payload

    ```text
    tebako-registry-status-1
    <payload>
    <version>
    <status>
    <reason or ->
    <advisories comma-joined or ->
    <replacement or ->
    <effective or ->
    ```

    `keyid` names the signing key's PRIMARY keyid (16 lowercase hex,
    spec 09 §9); `sig` is the inline signature (hex-encoded binary
    OpenPGP packets, the spec 41 §4 head-record spelling, or an armored
    PGP SIGNATURE block). An unsigned `yanked`/`quarantined` row on a
    signed registry is the named `UnsignedStatusRow` (exit 70 — fail
    closed like every other signed row); a tampered or broken signature
    is `StatusSignatureInvalid` (exit 71); a signature from a key other
    than the head key, or a keyid pin mismatch, is
    `StatusSignatureUntrusted` (exit 72); the registry's declared
    `signing.fingerprint` disagreeing with the config book's TOFU pin
    is `RegistryKeyMismatch` (exit 72; a book pin with no `signing:`
    block fails closed the same way). `status_signature` with no
    `signing:` block is `StatusSignatureWithoutSigningKey` (exit 65).
    Verification runs at `tebako add-registry`, `tebako registry
    validate`, every install/compose/spawn registry walk, and the shim's
    dispatch-time registry reads. `status_signature` is optional on an
    unsigned registry and on the grandfathered `withdrawn` tombstone;
    when present it always verifies.
  - **Resolver rules (status-aware selection).** Selection is
    status-aware and NEVER a silent version substitution:
    - **Exact pin** (`name@<version>`): exact identity. A `withdrawn`
      row is the named `WithdrawnPayload` refusal (exit 69 — never
      skipped); a `yanked`/`quarantined` row is the named
      `YankedPayload` / `QuarantinedPayload` refusal (exit 69) naming
      the reason, every advisory id and the replacement suggestion.
    - **Default / constraint / dependency-edge selection**: `withdrawn`
      keeps the legacy law (a selected withdrawn row refuses by name —
      `WithdrawnPayload`, exit 69); `yanked` and `quarantined` rows are
      **skipped when a healthy active alternative exists** (stderr note
      + journal `event=yank-skip`, naming the blocked row, its status,
      reason, advisories and replacement). When no healthy alternative
      satisfies, the newest matching blocked row refuses by name (exit
      69, the same details) — never a fallback to a different version
      and never a quiet miss. A blocked `default:` with a healthy
      sibling resolves the newest active row with the same skip note.
    - **`TEBAKO_ALLOW_YANKED`** (forensic override): `1`/`true`/`yes`/
      `on` admits a yanked or quarantined row with a loud stderr warning
      and a journal `event=yank-bypass` (naming the registry, payload,
      version, status, advisories, replacement, override). It never
      bypasses `withdrawn`. `0`/`false`/`no`/`off`/unset is off; any
      other value is the named `InvalidOverride` refusal (exit 64) —
      malformed values fail closed. Documented as forensic-only: it
      exists to recover evidence from an affected artifact, never as a
      normal resolution path.
    - **Already-installed artifacts**: running an installed payload
      whose origin registry (the `.registry` provenance marker) marks
      the installed version non-active prints a loud warning and
      journals `event=yank-installed-warning`, reading the cached
      registry copy only (never a network fetch at dispatch). It never
      deletes anything: `tebako uninstall` and `tebako install` remain
      the explicit verbs. `tebako install` of an affected version (cache
      hit included) applies the selection rules above before the cache
      is consulted.
    - **One implementation**: `RegistryVersion::row_status`,
      `RegistryPayload::select_version` / `select_satisfying` /
      `resolve_version` in tebako-resolve own the selection policy; the
      CLI installer, `tebako solve` (spec 42 §3 — yanked/quarantined rows
      are non-candidates, each its own exclusion reason) and the shim's
      dispatch-time resolution (runtime rows, pinned slices, cached
      registry reads) call it. Listing surfaces (`tebako info --remote`)
      render non-active rows with their status verbatim and never hide
      them; `tebako registry snapshot` renders the status verbatim
      (spec 41 §2).
    - **Exit codes (spec 06 §4 classes):** 69 the refusal class
      (`WithdrawnPayload`, `YankedPayload`, `QuarantinedPayload`), 70
      unsigned status on a signed registry (`UnsignedStatusRow`), 71
      invalid status signature, 72 untrusted/key-mismatched status
      signature or registry key mismatch, 64 malformed override, 65
      malformed status fields / replacement.
    - **Journal events:** `event=yank-refused`, `event=yank-skip`,
      `event=yank-bypass`, `event=yank-installed-warning` — the same
      `<unix seconds> event=<name> <key>=<value> …` grammar as every
      other journal line (`<key>=<value>`, `=`-free tokens; reason
      values are sanitized to one token), classified under the `install`
      event class of the structured audit record (spec 40 §5.2).
  - **Takedown / quarantine workflow (policy notes).** A publisher (or
    the index maintainer) moves a fleet off bad bytes by editing the
    row in `tpkg-registry.yaml` — `status: quarantined` while
    investigating, `status: yanked` once a reason, advisory ids and a
    replacement are known — re-signing the status row with the head key
    and committing (the spec 41 log records the snapshot). Consumers
    propagate within the registry cache TTL (24 h; `tebako
    update-registries` / `tebako bundle` refresh immediately); an
    affected mirror can only serve the old bytes until its next refresh
    — the signed row plus the log make a suppression visible. Rollback /
    appeal is a new revision of the same row (`status: active` or the
    status fields removed) signed the same way and journaled; nothing is
    deleted, so the audit trail keeps both states. Suggested operator
    SLA (documented policy, not enforced by code): acknowledge a
    critical/actively-exploited report and set `quarantined` on the
    affected rows within 24 hours, publish the `yanked` row with
    advisories + replacement within 72 hours, and announce the new
    version line (release assets remain immutable — spec 13 §2a). The
    `tebako registry retire` verb remains the lighter tombstone tool for
    single-row withdrawal (`status: withdrawn`); a `tebako registry
    yank` authoring helper is a follow-up.
  - **VEX / advisory-ledger coupling.** A yank/quarantine row's
    advisory ids and status feed the shared advisory model
    (`tebako-advisory`): `status_advisory_entries` emits one
    `AdvisoryEntry` per advisory id (a `quarantined` row with no id
    emits the synthetic id `tebako-status:<payload>@<version>`) with
    `component` = payload, `pin` = version, status `yanked` /
    `quarantined` (additive variants — the CVE-feed states `open` /
    `fixed-in-pin` / `not-applicable` are unchanged), `evidence` = the
    row's reason, `fixed_in` = the replacement when present and the
    deterministic `remediation`; `vex_json` renders the machine-readable
    VEX-shaped document (`tebako_vex_schema: 1`, schema card
    `docs/spec/schemas/vex.yaml`) mapping `open` / `yanked` /
    `quarantined` to `affected`, `fixed-in-pin` to `fixed` and
    `not-applicable` to `not_affected`. A full compliance-bundle
    integration is a follow-up (its consumer is a separate in-flight
    change).
  - **Offline bundle (light scope).** `tebako bundle` stages through
    the same install path, so a staged payload whose staged registry
    cache marks the version yanked/quarantined refuses at bundle-build
    time by the rules above (`TEBAKO_ALLOW_YANKED=1` in the bundle's
    environment admits it forensically). A standalone `tebako bundle
    verify` / `bundle install` command (the air-gap consumer-side check)
    does not exist on this base — when it lands it must run
    `Registry::from_yaml` + status-signature verification over the
    staged registry cache and refuse yanked/quarantined staged entries
    unless `TEBAKO_ALLOW_YANKED=1`, reporting each entry with its
    reason, advisories and replacement; recorded here as the follow-up
    rather than adding conflicting bundle code.
- **Host-triplet selection happens HERE, declaratively**: the dispatcher
  reads `platforms[host_triplet].artifact` (or `universal`), fetches THAT
  artifact from the named release. Never adapter-side guessing.
- **Concrete rows only (locked 2026-08-25, tebako#460).** A version
  carries a `universal:` row OR per-triplet rows — never patterns
  (`linux-*-*` is rejected at validation), never both. Identical bytes
  under multiple rows dedup naturally (content-addressed cache). A
  composition's `platforms:` assertion (spec 23 §13.3) CONSTRAINS the
  mirrored coverage — checked fail-closed against it — and NEVER
  extends it.
- **`kind: runtime` entries are edge-discoverable** (schema MINOR 1;
  SHIPPED 2026-09-25, spec 37 §8): the entry carries `engine:` (+ optional
  `implementation:`), and a payload's `kind: runtime` DEPENDS edge
  (spec 30 §1) discovers it by (engine, implementation?, constraint);
  the matched version's `release.ref` derives the download base
  (spec 05 §2's per-engine chain, the zero-config path for third-party
  runtimes). Runtime entries predating MINOR 1 carry no `engine:` and
  stay invisible to edges. **The payload-level spelling is the one
  authored grammar (2026-10-08, tebako#549, MINOR 8):** the version-level
  `implementation:` remains a compat READ (MINOR 2 — already-published
  registries keep resolving) but is never authored anew, and a
  version-level `engine:` parses to nothing; `tebako registry validate`
  names the old spelling, a mix of both spellings, and the misplaced
  `engine:` key as producer-gate violations, so a registry PR fails its
  own CI leg instead of publishing a decorative axis.
- **Bundle-era runtime rows name the bundle** (additive, 2026-09-24,
  spec 36): `platforms[<triplet>].artifact` is `<stem>.tar.gz` and the
  row's `sha256` pins the bundle, whose members unpack into the runtime
  store (spec 36 §4). Per-file-era rows keep naming the exe — the
  mirror is faithful to what the pinned release serves, era by era, and
  `status: withdrawn` means the same on both.
- `tebako add-registry <ref>` registers one; shipped config has ZERO
  registries (explicit only — spec 16).
- Install = resolve the registry → select the host entry → download →
  verify (sha256 and/or OpenPGP signature, spec 09) → content-addressed
  cache (`~/.tebako/payloads/<name>/<version>.tfs`) → register shims
  (spec 07). An install whose selected entry is `kind: runtime` refuses
  BEFORE any download (2026-10-07, tebako#672): the named
  `RuntimeKindNotInstallable` error (exit 65) points at the working
  paths — `tebako install <the app that needs it>` (its
  runtime_requirement resolves the runtime) or `tebako use --runtime
  <engine>@<langver>[:<tebako>]`. Runtimes flow through the runtime
  cache, never the payload store.
- A developer's release flow: press → sign → upload payloads → commit
  `tpkg-registry.yaml` (a `tebako publish` helper later; manual first).

## 2a. The registry-of-registries (the chase — tebako#1100)

A registry document MAY carry `packages:` rows — the catalog axis that
makes a registry a registry-OF-registries (tebako-packages/index is the
first; a community index any third party opens is the general case).
One row points at one feedstock's own registry document:

```yaml
schema_version: 1
packages:
  - name: hello                          # the payload the feedstock serves
    kind: toolkit                        # informational; the chased row's own kind governs
    summary: GNU hello                   # optional, display only
    registry: tfs:github:tebako-packages/hello   # a §2 registry reference (any form, ?sha256= pin honored)
```

- **The chase (locked).** When a payload-name lookup MISSES in a
  registered registry that carries `packages:` rows — at install time,
  at dispatch time, in a dependency edge's walk — resolution chases each
  row's `registry:` exactly ONE bounded hop: the referenced registry is
  fetched and the payload resolves there. Rows are chased in document
  order; a registry already fetched under another row is not re-fetched.
  The chased document is fetched through the SAME machinery as any
  registry: `?sha256=` pins verify, the dispatch-time cache (24 h TTL)
  and the stale-serve rule apply, and `TEBAKO_OFFLINE=1` is
  cache-or-named-error per hop (spec 05 §4).
- **The one-hop bound (locked).** A chased document's own `packages:`
  rows are INERT — their presence is recorded in the journal, they are
  never followed. There is no transitive chase and no recursion, so a
  chase graph can never loop. A row naming the registry that carries it
  (canonical reference equality) is the named `ChaseCycle` refusal — a
  cycle is a malformation of the chasing document, not a miss.
- **Hop failures are soft, never silent.** A hop whose registry fails
  to fetch or parse is recorded with the row's ref and the failure
  reason, and the rest of the chase proceeds (a broken feedstock never
  takes the catalog down with it). An overall miss is the same named
  miss as before the chase existed, extended to list every chased
  registry by name — each failed hop with its own reason, the
  channel-enumeration discipline of spec 05 §2 applied to the chase.
- **The trust discipline is unchanged (locked).** The chase extends
  RESOLUTION only. A chased registry mirrors resolution fields (spec 03
  §4 tier 3) exactly like a registered one; every artifact still
  verifies against its own row's sha256 pin and its own `signature:`
  block at fetch/install (spec 09) — never per run. The book entry's
  policy (`require_signed`, spec 37 §2) applies to a chase hit
  unchanged: the policy binds the channel the operator registered, and
  the chase is that channel's namespace extension. The origin binding
  (spec 37 §7) records the REGISTERED registry's reference as the
  origin — a payload installed through the chase re-resolves through
  the same book entry, never through a reference the book does not
  hold. The journal records every hop (`event=registry-chase`, the
  chasing registry, the chased ref, the payload name, the outcome).
- `tebako add-registry` of a registry carrying `packages:` rows probes
  the chase and reports it — `N feedstock registries, M payload rows` —
  with each hop failure named as a warning; the add itself succeeds or
  fails on the registry document alone (a broken chase ref never blocks
  a registration, and the probe never writes to the book).
- **Scope of this amendment (locked):** payload-row resolution only.
  The runtime download-base chain (spec 05 §2) reads the registered
  registries exactly as before — a chased document's `kind: runtime`
  entries are not a runtime channel in this amendment.
- **Producer gate.** A `packages:` row whose `name` is not a single
  path component, whose `registry:` does not parse as a §2 registry
  reference, or that duplicates another row's name is a named registry
  validation error at `Registry::from_yaml` — the same client-side gate
  the payload rows ride (`tebako registry validate` reports it).
- **Reader tolerance (the evolution law, spec 18 §3):** pre-chase
  readers ignore `packages:` rows as unknown keys — a catalog registered
  with an old tebako resolves zero chased rows, exactly the pre-chase
  behavior (never a mis-resolution, and the user-facing steer to the
  aggregate is unaffected). Fields a row carries beyond the grammar
  above (`key_url:` and future keys) are ignored on read.

## 3. Fetch discipline

- In-process HTTP only (spec 01): ureq + rustls + webpki-roots bundled;
  OS roots opt-in via `TEBAKO_TLS_PLATFORM_ROOTS`; `file://` mirrors for
  tests and air-gapped sites.
- Git protocol via `gix` (gitoxide) when `tfs+git:` needs smart-protocol
  fetch — never the git CLI.
- **Bounded git fetches (2026-12-02, tebako#1176):** the git-protocol
  read — the anonymous `tfs:github:` cold read included (tebako#980's
  budget-saving path) — carries tebako-http's one per-request budget
  (the `GLOBAL_TIMEOUT` SSOT) on EVERY request of the clone, the refs
  probe and the pack fetch alike, injected into gix's reqwest backend
  through the transport-options channel and merged over the
  repository-derived options (an ambient gitconfig's proxy keeps
  applying). gix's backend hardcodes a 20 s connect bound and ships no
  read bound of its own — without the injection a peer that accepts and
  never answers parked the fetch forever. A stalled peer now fails with
  the named `GitFetchTimeout` error (exit 69, the unavailable class)
  naming the URL, the phase (`connect` / `read`), and the budget —
  bounded by construction, safe to retry, never a silent hang. And the
  wait is loud (spec 05 §2's never-silent law extended to a wait with no
  server schedule): while a remote clone runs, a still-waiting line
  prints every 30 s naming the fetch, the elapsed wait, and the bound.
- The capability is per-binary, not per-ecosystem. The shipped
  `tebako-bootstrap` (the 3 MiB-gated loader) links tebako-resolve with
  the `git` feature OFF: `tfs+git:` lock sources fail closed with the
  named `GitAdapterDisabled` error (steer to managed mode — `tebako
  install` / the shim — or mirror to `tfs+https:`). The toolchain
  (tebako CLI, tebako-shim, tfs CLI) always carries the full surface.
  General rule: an optional capability is a cargo feature on the owning
  crate — default ON for the toolchain, OFF for the bootstrap, named
  error when compiled out.
- Atomic fetch: download to tmp, verify digest, rename; concurrent
  fetchers coordinate via the cache lock (spec 05); a partial fetch is
  invisible. `TEBAKO_OFFLINE=1`: cache hit or hard error.
- **Private GitHub repos (2026-09-15 amendment):** with an ambient token
  (`TEBAKO_GITHUB_TOKEN`, then `GITHUB_TOKEN`, then `GH_TOKEN` — the
  first non-empty wins), the GitHub adapter
  resolves assets to their API URL
  (`/repos/{o}/{r}/releases/assets/{id}`) instead of
  `browser_download_url` — private repos answer 404 on the anonymous
  browser URL. The fetch requirements the choice implies are declared ON
  the asset descriptor the adapter returns (`accept` — the API serves
  JSON metadata without `application/octet-stream`; `authenticate` —
  credential-eligibility), never inferred from URL text downstream; the
  bearer rides `api.github.com` ONLY (never the browser or CDN hosts,
  never a redirect target). Anonymous transports keep the browser URL:
  the CDN path spends no API rate budget and carries no credential. A
  private asset with NO token is the ordinary named `NotFound`, never a
  fallback chain.
- **The anonymous release-enumeration degrade (2026-11-24,
  tebako#1113):** on the anonymous tier the GitHub releases/tags listing
  read owns its own throttle schedule — never the transport's hidden
  retry. On a 403/429 carrying the rate-limit shape the read degrades in
  order: (a) when the asset name is already known — every `#artifact`
  reference, the registry row's per-triplet pick, and the
  release-artifact registry form — the read answers the tag-name
  download URL (`releases/download/<tag>/<asset>`, the browser/CDN
  shape), which needs NO listing; the artifact still verifies byte-exact
  against the row's sha256 pin (enumeration is discovery only — the
  trust discipline is unchanged); (b) otherwise the read backs off with
  jitter and retries a bounded budget — the server's own schedule hint
  (Retry-After / X-RateLimit-Reset) honored exactly, else tebako-http's
  60 s × 2ⁿ under a deterministic ±25 % jitter keyed on the URL and the
  round — then fails with the named `AnonymousRateLimited` error (exit
  69) naming the host, the exhausted budget, and the remediation (an
  ambient token raises the api.github.com budget from 60 to 5000
  requests/h per the env order above). Never a bare 403. The
  credentialed tier is untouched: its listing rides the transport's own
  retry discipline, and the tag-URL degrade never substitutes for the
  API asset URL a private repo needs.
- Digest mismatch → the named sha error (exit 70); nothing enters the
  cache.

## 3a. Run-time payload resolution grammar (tebako#460)

The L2 package manifest's resolution rows carry the SAME reference grammar
as §1 plus the press-locked pin: `ref` (the registry/source reference),
`version` (the locked concrete version), and `sha256` (the locked digest).
Run-time resolution consumes the locked pair ONLY — the ref locates, the
digest decides; a version resolved fresh that disagrees with the lock is the
trust-error class, never a silent swap. Registries, offline mode, and the
fetch discipline (§3) are identical with the runtime's own chain.

## 3b. Ephemeral resolution (`tebako x`, tebako#1453)

`tebako x <name>[@<version>]` resolves a payload from the REGISTERED
registries without installing it: the resolution is §2's registry walk
through the `tebako install` resolver (the `packages:` chase of §2a, the
row-status rules, the signed-row policy, the signed index mirror of spec
41 §10 — one resolver, never a second reading of a registry). The
version chain is install's: `@<version>` names exactly that version row;
omitted, the resolving registry's `default:` (§2). The
`<alias>/<name>` scope form (spec 37 §3) narrows the walk to one book
entry. A name no registered registry carries is the named resolver miss
(exit 65) listing the registered registries; a name several registered
registries carry is `AmbiguousRegistries` (exit 65) naming the alias
remedy. No default registry, no search chain, and no §1 reference form
(a `tfs:…`/`tfs+…`/`https://…`/`file://` target is `tebako install
<ref>`'s).

The fetched bytes take §3's fetch discipline verbatim (the signature
arms before the sha pin, the identity gate before placement, flock +
tmp/rename) and land in the store's EPHEMERAL area
(`<TEBAKO_HOME>/ephemeral/payloads/<name>/<version>.tfs`, TTL-bound,
spec 16 §3.7) — never the installed `payloads/` record, never a shim,
never a link-owner or alias claim. `TEBAKO_OFFLINE=1` (and the air-gap
mode): an unexpired ephemeral entry answers without a registry read; a
miss is the named refusal (exit 69) before any registry read.

## 4. Enterprise networking — proxies and trust anchors (2026-09-06 amendment)

Every fetch the loader or the toolchain makes rides ONE client
(`tebako-http::build_agent`); the policy below is resolved once per
process from the environment merged over the `network:` section of
`~/.tebako/config.yaml` — **env wins per key** — and installed before
the first request (agent construction caches the transport). The
resolution is journaled (`event=network-config …`) with proxy
credentials REDACTED (`http://***@host:port`). There is no verify-off
spelling, and there never will be.

**Proxy.**

- Env: `HTTPS_PROXY` / `HTTP_PROXY` / `ALL_PROXY` / `NO_PROXY` (both
  cases), the de-facto grammar: comma list, suffix match, `*`;
  localhost is always direct. Config mirror: `network.proxy: <url>`.
- Precedence: env → config → direct. Credentials ride the URL
  (`http://user:pass@host:port`) — the only auth spelling.
- HTTPS rides CONNECT through the proxy; TLS terminates at the TARGET.
  An inspecting proxy re-encrypts — that is what the trust half below
  is for.
- Named errors, never a silent fallback: `ProxyUrlInvalid`,
  `ProxySchemeUnsupported` (no SOCKS), `ProxyAuthRequired` (a 407 the
  URL's credentials did not satisfy). Configuration errors are
  deterministic: retry loops return them immediately, never as
  `IndexUnavailable`, never retried.

**Trust anchors** — three spellings, all fail-closed:

1. `webpki` (default, unchanged): the bundled Mozilla roots.
2. `platform`: the OS store (GPO/MDM-pushed enterprise roots) — env
   `TEBAKO_TLS_PLATFORM_ROOTS` (since v2.0.0) or
   `network.tls_roots: platform`.
3. Additive: `network.extra_ca: [<pem>…]` / `TEBAKO_EXTRA_CA`
   (os-path-list separator) — the PEMs parse at client build INTO the
   bundled store (never instead of it). Combining `platform` with
   `extra_ca` is the named `ExtraCaWithPlatformRoots` error (the OS
   verifier trusts exactly the OS store — push the CA there instead).
   A malformed or unreadable PEM is `ExtraCaMalformed` /
   `ExtraCaUnreadable` at startup — never a silently skipped file.

**The eMudhra distrust policy (2026-10 amendment).** eMudhra's
intermediate CA private keys were generated with recoverable entropy
(one key is literally the integer 4). tebako excludes the CA outright
from every trust set this stack assembles:

| Assembled set | Owner | Distrust effect |
|---|---|---|
| bundled Mozilla roots (`webpki` / default) | tebako-http `distrust` | every eMudhra/emSign root is dropped before install; `RootCerts::WebPki` is never used (it would bypass the filter) |
| additive `extra_ca` PEMs | tebako-http `netconfig` | a file carrying a distrusted cert is the named `ExtraCaDistrusted` — never a silent drop |
| operator CA store (`$TEBAKO_HOME/trust/ca`) | tebako-driver `materialize` | a store file carrying a distrusted cert is a named 65 naming `tebako trust remove` |
| driver platform enumeration (merged runtime bundle) | tebako-driver `materialize` | every distrusted DER is dropped before the merge; the drop is debug-journaled; a store that reduces to zero is a named 65 |

Identity is lexical over the certificate DER (subject/issuer DN
markers `eMudhra` / `emSign`, case-insensitive) — it survives
re-issues, cross-signs, and the Microsoft-only `emSign Root TLS/CS
CA - G3` pair. The compromised intermediates (including the
AAA-cross-signed ones) are additionally blocked at verification time by
rustls-webpki ≥ 0.103.16's SPKI blocklist; the bundled-root floors are
`webpki-root-certs` / `webpki-roots` ≥ 1.0.10 (which drop
`emSign ECC Root CA - G3` upstream). Platform mode trusts the OS store
as-is at the TLS verifier (the OS owns its own distrust); the driver
still filters the enumerated blocks it merges into a runtime bundle.

**Capability gating** (§3's general rule applied): `network` is a
cargo feature on tebako-http — default ON for the toolchain, OFF for
the size-gated bootstrap. Compiled out, a set proxy env or
`TEBAKO_EXTRA_CA` fails closed with the named `NetworkingCompiledOut`
error identifying the variable; the bootstrap never silently ignores a
policy the operator asked for. `TEBAKO_TLS_PLATFORM_ROOTS` is NOT part
of the feature — the platform-verifier opt-in shipped in v2.0.0 and
stays always-on in every build, bootstrap included. The config mirror
is read by the toolchain (shim / CLI) at startup; the size-gated
bootstrap reads env policy only — enterprise fleets push policy as
system env (GPO/MDM), which both channels honor.

```yaml
# ~/.tebako/config.yaml — every key optional; env wins per key
network:
  proxy: http://user:pass@proxy.corp:3128  # CONNECT proxy
  tls_roots: platform                       # default: webpki
  extra_ca: [/etc/pki/corp-root.pem]        # additive; not with platform
```

The payload side (a packaged Ruby/Python process making its OWN TLS
connections) is out of the loader's scope: it rides the runtime's
`SSL_CERT_FILE` semantics — spec 22 §4.
