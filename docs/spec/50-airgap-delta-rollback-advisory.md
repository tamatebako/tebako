# 50 — SOTA air-gap: delta and rollback bundles + offline advisory/VEX refresh

**Status: SHIPPED** (`tebako bundle delta`, `tebako bundle upgrade` over a
delta, `tebako bundle rollback`, `tebako advisory bundle|apply|verify`, and
the `--max-age` freshness gates in `tebako advisory verify` and `tebako
audit`). Owner modules: `crates/tebako-cli/src/bundle.rs` (delta,
upgrade, rollback) and `crates/tebako-cli/src/advisory.rs` (advisory
bundle, apply, verify); the reused owners are `crate::bundle` (the
offline bundle layout, integrity manifest, upgrade, journal),
`crate::compliance` (the one signing lane, the mechanical VEX derivation,
the trusted-keyring arm verification) and `tebako-advisory` (the ledger
model). Schema card: `docs/spec/schemas/airgap-bundle.yaml`.

## 1. The property

Air-gapped hosts cannot re-download whole bundles for every update and
cannot reach an advisory feed. They need:

- **minimal, signed delta bundles** that carry only changed content
  between two published bundles;
- **atomic upgrades** that refuse a delta built for a different installed
  bundle, journal every swap, and are **reversible** by one verb;
- **a portable advisory/VEX snapshot** an air-gapped site can carry in,
  apply offline, and whose **freshness is enforced by name** — a stale
  snapshot fails, never passes silently.

Everything here is offline by construction: no fetch path is linked into
the delta, upgrade, rollback, advisory bundle, apply or verify verbs, and
every one of them runs with `TEBAKO_OFFLINE=1` and no network.

## 2. The delta bundle

```
tebako bundle delta <old> <new> --output <dir|archive> \
       [--key <keyid> | --key-file <path>] \
       [--pqc-key <keyid> | --pqc-key-file <path>] [--json]
```

`<old>` and `<new>` are verified bundles (a bundle directory or a
`.tar.gz` archive, the same sources `bundle verify` / `bundle diff`
take). The output path is a directory, or a `.tar.gz` / `.tgz` file when
it carries that suffix (deterministic pack, the compliance bundle's
packer).

**This delta is file-scoped (bundle trees).** The single-file sibling —
content-defined chunking over one image or pressed package, carrying only
the chunks the new artifact has and the old one lacks — is the **image
delta** (spec 55): `IMAGE-DELTA.yaml` + `chunks/sha256/`, the same
both-arms-mandatory signing rule through the same signing lane, and the
same arms verifier (`bundle::verify_manifest_arms`) and layout gate. A
press re-pack of a changed tree is the image delta's case; a bundle
update is this delta's.

```
<delta>/
  DELTA.yaml                                the schema-1 manifest (below)
  blobs/sha256/<sha256>                     one blob per added/changed file
  signatures/DELTA.yaml.asc                 classical detached arm
  signatures/DELTA.yaml.pqc.asc             PQC (composite) detached arm
```

**Content addressing.** A changed or added regular file is carried once,
at `blobs/sha256/<sha256>` named by its own digest; the delta manifest
pins that digest and size. An **untouched** entry (same path, same
manifest digest/size or same symlink target in both bundles) is named by
count only (`unchanged`) and carries **no blob** — its content address is
unchanged and its bytes are never copied. The blob set is exactly the
set of digests the manifest references (the changed/added files plus the
target's integrity manifest blob).

**The bundle digest.** Neither bundle is copied wholesale, so the delta
binds the **bundle digest**: the sha256 of the canonical rendering of a
bundle's integrity manifest (`BUNDLE.files.yaml`) — entries sorted by
path, each `path\tfile\tsha256\tsize` or `path\tlink\ttarget` — spelled
`sha256:<hex>`. Two bundles whose trees are byte-identical share one
digest; the delta's `base` and `target` endpoints carry the old and new
digests (with the payload name and version).

**`DELTA.yaml` (delta_bundle_schema 1; additive-only).**

| key | meaning |
|---|---|
| `delta_bundle_schema` | integer `1`; any other value is a named refusal (65) |
| `generated_at` | RFC 3339 UTC (`reproducible_stamp`) |
| `generator` | `{name: tebako, version}` |
| `base` | `{bundle_digest, payload, version}` — the old bundle |
| `target` | `{bundle_digest, payload, version}` — the new bundle |
| `entries` | one row per added / changed / removed path (below) |
| `unchanged` | the count of untouched entries (never carried) |
| `manifest` | `{path, sha256, size, blob}` — the target's integrity manifest blob |
| `signed` | `true` (a delta is always signed) |
| `signer` | `{keyid, pqc_keyid}` — both arms are mandatory |
| `signatures` | `{arms: [{path, arm: classical\|pqc, keyid, covers: DELTA.yaml}]}` |

**`entries[]` rows.** `{path, op: add\|change\|remove}` plus, for
`add`/`change`: `sha256`, `size`, `blob` (regular file) or `symlink`
(the link target, no blob). A `remove` row carries no content. Paths are
safe bundle-relative paths (the integrity manifest's rule); duplicate
paths are a named refusal.

**Signing — both arms, mandatory.** The delta is signed through the one
signing lane (`tebako-pkg::sign`, `--no-sums`) with BOTH arms: a
classical `.asc` AND a PQC `.pqc.asc` over the exact `DELTA.yaml` bytes.
The signing key must be dual-mode (carry the composite PQC subkey) or
`--pqc-key` / `--pqc-key-file` must name the PQC key; a classical-only
key is refused by name (71). No key at all is a named usage refusal (65).
`DELTA.yaml` records its own arms (the manifest is signed in a second
pass after the arm list is written — the compliance bundle's pattern).

## 3. `tebako bundle upgrade <installed> <delta|bundle>`

The target is an installed prefix (`BUNDLE.yaml` + integrity manifest) or
a `TEBAKO_HOME` store (`config.yaml` / `payloads/` / `runtimes/` /
`shims/`), detected as in spec 16 §6.1. The source is a **delta** when
its root carries `DELTA.yaml`, else a full bundle (`BUNDLE.yaml`) — a
directory or a `.tar.gz` archive in both cases.

**Delta apply (in order; every check precedes the first write):**

1. **Manifest** — `DELTA.yaml` parses, `delta_bundle_schema: 1`, paths
   safe and unique, ops in `add` / `change` / `remove`.
2. **Signatures** — `signed: true`, a classical AND a PQC arm over
   `DELTA.yaml`, each arm's declared keyid equal to the recorded signer,
   each arm file present and cryptographically verified against the
   trusted keyring (`tebako_signer::verification_keyring`, the compliance
   verify trust input). Missing/invalid arm (71), untrusted signer (named
   in the 71 message with the `tebako keys import` remedy).
3. **Blobs** — every referenced blob exists at its content address,
   hashes to its pinned sha256 and matches its pinned size; the target
   manifest blob parses as an integrity manifest and its **bundle digest
   equals `target.bundle_digest`** (70 on any mismatch).
4. **Base digest** — the installed bundle digest (the prefix's integrity
   manifest digest, or the home's `bundle-state.yaml` digest) must equal
   `base.bundle_digest`. A different installed bundle is the named
   **base digest mismatch** refusal (70) naming the installed digest, the
   expected digest and the expected payload/version — the delta is never
   applied to the wrong base. A home with no `bundle-state.yaml` (a
   legacy install) is a named usage refusal (65).
5. **Stage + snapshot + swap** — every new byte is staged beside the
   target first, the rollback snapshot is committed (below), then each
   destination swaps by rename. An `add`/`change` of `home/journal.log`
   preserves the installed append-only journal; a home layout skips
   `bin/`, `BUNDLE.yaml`-level paths and `home/shims/` (noted).
6. **Journal** — `event=bundle-upgrade name=… version=… mode=prefix|home
   via=delta added=… changed=… unchanged=… removed=… base=<digest>
   source=<delta path>`.

A full-bundle source takes the same staging/snapshot/swap engine and
journals `event=bundle-upgrade … via=bundle` (the `bundle-upgraded`
spelling is retired; the event is the one the upgrade path emits for
both sources).

**Profile-carrying bundles (spec 48 §1).** A bundle created with
`--profile` stages its profile files (`home/profile/profile.yaml`,
`home/profile/files/…`) as ordinary integrity-manifest entries, so a
delta carries profile changes like any other content. After the swap the
upgrade re-applies the new manifest's declared profile modes
(`apply_profile_modes`: declared file modes, read-only CA/anchor files)
and journals `event=profile-applied id=… sha256=… files=… ca=… anchors=…`
before the `bundle-upgrade` line — a profile bundle upgrades and rolls
back through the same verbs as any other bundle.

**The rollback snapshot.** Before the first destination is touched, the
upgrade snapshots every path it will replace or remove into a hidden
sibling of the installed target, `<parent>/.tebako-bundle-rollback-<name>/`
(outside the installed tree, so a prefix's integrity manifest never sees
it):

```
state.yaml                    schema 1: layout, from/to endpoints, created_at, entries
blobs/<sha256>                content-addressed copies of the replaced files
```

Each `entries[]` row is `{path, existed, sha256?, size?, mode?, symlink?,
blob?}` — `mode` is the file's recorded permission bits (a restore
reproduces the exact mode: a profile's `0600`/read-only files, an
executable tool), and `existed: false` marks a path the upgrade created
(a rollback removes it). `state.yaml` is committed (tmp + rename) BEFORE
any swap; a failure mid-apply therefore leaves a complete snapshot. One
snapshot is kept: a further upgrade replaces it (single-level rollback).

**`--json`.** `bundle delta --json` prints one `schema_version: 1`
document (`output`, `base`/`target` identities + digests, the counts, the
signer keyids).

## 4. `tebako bundle rollback <installed>`

```
tebako bundle rollback <installed-prefix-or-home> [--json]
```

- No recorded snapshot is a named usage refusal (65): `no recorded
  previous snapshot for <target>`.
- A snapshot whose recorded target digest differs from the currently
  installed digest is refused (70) — a rollback never restores over a
  tree that changed since the snapshot.
- Every snapshot blob is verified against its recorded digest, staged
  beside its destination with its recorded mode, then swapped by rename;
  `existed: false` paths are removed.
- Journal: `event=bundle-rollback name=… version=… mode=prefix|home
  restored=… removed=… target=<path>`.
- The snapshot is consumed once (the state directory is removed); a
  second rollback is the named "no recorded snapshot" refusal.
- `--json` prints one `schema_version: 1` document (`layout`, `target`,
  `payload`, `version`, `restored`, `removed`).

## 5. The advisory snapshot bundle (`tebako advisory`)

```
tebako advisory bundle [--sbom <sbom.cdx.json>] [--ledger <ledger.yaml>]
                       [--max-age <days>] --out <dir|archive>
                       [--key <keyid> | --key-file <path>]
                       [--pqc-key <keyid> | --pqc-key-file <path>] [--json]
tebako advisory apply <bundle-dir-or-archive> --offline [--json]
tebako advisory verify [<bundle-dir-or-archive>] [--max-age <days>] [--json]
```

**Bundle layout.**

```
<bundle>/
  advisory-bundle.yaml                the schema-1 manifest (below)
  advisories/advisory-ledger.yaml     the ledger snapshot, verbatim
  vex.json                            OpenVEX 0.2.0, mechanically derived (spec 45 §5)
  sbom.cdx.json                       only with --sbom (the supplied inventory, verbatim)
  README.txt                          the offline apply/verify commands
  signatures/<evidence>.asc           classical arms (when signed)
  signatures/<evidence>.pqc.asc       PQC arms (when the key carries the subkey)
```

**The ledger.** `--ledger <ledger.yaml>` supplies the snapshot; without
it the locally applied snapshot (`$TEBAKO_HOME/advisories/
advisory-ledger.yaml`) is the source; with neither, a valid empty ledger
is emitted and recorded `ledger_source: empty` (never invented, never
omitted). The ledger is parsed through `tebako-advisory`'s validator
(fail closed).

**The installed set.** `--sbom <sbom.cdx.json>` supplies the CycloneDX
1.6 inventory; otherwise the inventory is derived from the home store's
installed payloads (`payloads/<name>/<version>.tfs`) as
`pkg:generic/<name>@<version>` components (`inventory_source:
installed-store`, or `empty`). `vex.json` is derived from the ledger
against that inventory by the compliance bundle's ONE derivation
(`crate::compliance::derive_vex_statements`); an advisory entry that does
not resolve to exactly one inventory component is a named refusal (65).
`--max-age <days>` records the snapshot's validity window:
`max_age_days` and `expires_at = generated_at + max_age_days`.

**`advisory-bundle.yaml` (advisory_bundle_schema 1).** `generated_at`,
`generator`, `max_age_days`/`expires_at` (when given), `inventory_source`,
`ledger_source`, `components` (`[{name, version, purl}]`, the VEX
derivation inventory), `advisory_entries`, `vex_summary` (`statements`,
`affected`, `not_affected`, `under_investigation`), `signed`, `signer` /
`unsigned_note`, `evidence` (`[{path, role, sha256, size, source?}]`) and
`signatures.arms`. Signing is opt-in and loud (the compliance bundle's
rule): `--key`/`--key-file` emit the classical arm (plus the PQC arm when
the key carries the subkey or `--pqc-key*` names one) over every evidence
file and the manifest; without a key the bundle is emitted UNSIGNED, the
manifest records `signed: false`, and the CLI warns on stdout and stderr.

**`apply --offline`** verifies the bundle first — completeness (no
unexpected file, no symlink), evidence digests/sizes, the ledger, the
mechanical VEX derivation (a `vex.json` differing from the derivation is
a named `EX_TEBAKO_ADVISORY` refusal), the signature arms (71 on
missing/invalid/untrusted, `TEBAKO_REQUIRE_SIGNED=1` refuses unsigned),
and the freshness window — then replaces `$TEBAKO_HOME/advisories/`
atomically (staging dir + swap) with `advisory-ledger.yaml`, `vex.json`
and `snapshot.yaml`, and journals `event=advisory-applied
ledger_entries=… vex_statements=… components=… signed=… expires=…
source=…`. `--offline` is the only mode; no network call exists on the
path.

**`snapshot.yaml` (snapshot_schema 1).** `bundle_digest` (the applied
bundle manifest digest), `generated_at`, `max_age_days`/`expires_at`,
`applied_at`, `ledger_source`, `inventory_source`, `ledger_sha256`,
`vex_sha256`, `components`, `advisory_entries`, `vex_statements`,
`signed`, `signer`.

### 5.1 Freshness — enforced by name, never silent

- `advisory apply` refuses a bundle past its `expires_at` (84).
- `advisory verify <bundle>` enforces the bundle's recorded window and
  any `--max-age <days>` (the stricter wins).
- `advisory verify` (no target) re-verifies the applied snapshot —
  ledger digest, VEX digest, the mechanical VEX derivation, the counts —
  and enforces the recorded window and `--max-age`. An absent snapshot is
  a named refusal (84).
- `tebako audit --max-age <days>` is the audit gate: the applied advisory
  snapshot must exist and be no older than `<days>` days (measured from
  `generated_at`), else the audit fails by name (84) before it reads the
  ledger. `audit` stays read-only (the gate only reads the snapshot).
- Age is measured from `generated_at` — when the advisory data was
  produced — never from when it was applied.

The stale refusal spells the age, the window, the expiry timestamp and
the remedy (`tebako advisory bundle` / `tebako advisory apply`).

**`--json`.** `advisory bundle|apply|verify --json` each print one
`advisory_schema: 1` document on stdout (the banner moves to stderr).

## 6. Exit codes and named errors

| code | name | meaning |
|-----:|------|---------|
| 0 | — | delta produced / upgraded / rolled back / advisory bundle produced / applied / verified fresh |
| 65 | `EX_TEBAKO_USAGE` / `EX_TEBAKO_MANIFEST` | occupied output, missing or unknown flags, an unsigned delta request, malformed `DELTA.yaml` or `advisory-bundle.yaml`, unsafe or duplicated paths, an unreadable/malformed archive, an unknown upgrade target layout, a home with no `bundle-state.yaml`, an advisory ledger or SBOM that does not parse, a missing recorded rollback snapshot |
| 70 | `EX_TEBAKO_INTEGRITY` | delta blob missing / digest or size mismatch, target manifest digest disagreeing with `target.bundle_digest`, **delta base digest mismatch**, a rollback state whose target digest disagrees with the installed bundle, a rollback snapshot blob missing or tampered |
| 71 | `EX_TEBAKO_SIGNATURE` | a delta that is unsigned, missing either arm, declared with a mismatched keyid, tampered or signed by an untrusted key; an advisory bundle claiming `signed: true` without valid arms, carrying `.asc` files while claiming `signed: false`, or unsigned under `TEBAKO_REQUIRE_SIGNED=1`; a classical-only key asked for a delta |
| 84 | `EX_TEBAKO_ADVISORY` | an advisory finding: a stale snapshot or bundle (past `expires_at` or `--max-age`), an absent applied snapshot where the freshness gate requires it, a `vex.json` or evidence that disagrees with the snapshot's recorded digests or the mechanical derivation (`tpkg::EX_TEBAKO_ADVISORY`) |
| 74 | `EX_TEBAKO_IO` | an input/output file cannot be read or written; `$TEBAKO_HOME` cannot be resolved |

Every refusal names the path, digest, keyid or window at fault.

## 7. The offline end-to-end proof

`crates/tebako-cli/tests/sota_airgap.rs` runs with `TEBAKO_OFFLINE=1`, a
`file://` bundle fixture and an isolated `TEBAKO_HOME`:

1. bundle v1 installs into the isolated home (`event=bundle-installed`);
2. `bundle delta v1 v2 --output <dir>` emits a dual-signed delta whose
   blobs are exactly the changed content addresses (untouched entries
   carried by count only, no blob); the same flow also emits a `.tar.gz`
   delta and applies it to a prefix install;
3. `bundle upgrade <home> <delta>` updates the payload, preserves
   untouched files (same inode), and journals `event=bundle-upgrade …
   via=delta`;
4. applying the same delta again fails by name (`base digest mismatch`,
   70) and touches nothing;
5. `bundle rollback <home>` restores the previous payload and state,
   journals `event=bundle-rollback`, and consumes the snapshot (a second
   rollback is the named "no previous snapshot" refusal);
6. `advisory bundle` → `advisory apply --offline` → `advisory verify`
   passes fresh; a snapshot aged past its window fails `advisory verify`,
   `advisory verify --max-age` and `audit --max-age` by name (84), and a
   bundle generated in the past is refused by `apply` and `verify` by
   name;
7. a delta with no key, a classical-only key, a tampered manifest or a
   dropped PQC arm each fail closed by name;
8. a profile-carrying bundle (spec 48 §1) deltas, upgrades and rolls
   back through the same verbs: the profile's staged file keeps its
   declared mode after the delta upgrade and after the rollback.

## 8. Scope and limits

- **Delta sources are verified bundles.** The delta compares the two
  bundles' verified integrity manifests; it never builds one from loose
  files.
- **Single-level rollback.** Each upgrade records the snapshot of the
  state it replaced; a later upgrade replaces the snapshot. Nested
  rollback would need a versioned snapshot chain, which is out of scope.
- **Profile bundles compose with the delta lane.** The profile block
  rides the integrity manifest (spec 48 §1); its staged files are normal
  content-addressed entries and its modes are re-applied after an
  upgrade and restored from the rollback snapshot's recorded modes.
- **Home layouts carry `bundle-state.yaml`.** A prefix install's
  integrity manifest is its state; a home install (`bundle install
  --home`) additionally writes `$TEBAKO_HOME/bundle-state.yaml` (schema 1:
  `bundle_digest`, `payload`, `version`, `installed_at`, `source`) so a
  delta's base check has the installed digest. A home installed before
  this verb existed is refused by name on the delta path and accepts a
  full-bundle upgrade.
- **Advisory freshness is about the data, not the transport.** The
  window is measured from `generated_at`; an air-gap courier delay eats
  into the window by design.
- **One VEX derivation.** The advisory bundle reuses the compliance
  bundle's mechanical derivation verbatim; a hand-edited `vex.json` is a
  named refusal, never a "better" document.
- **Unsigned advisory bundles stay first-class** (loud on stdout and
  stderr); `TEBAKO_REQUIRE_SIGNED=1` makes them fail closed. A delta is
  always dual-signed.
