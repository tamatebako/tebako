# 48 — Air-gap configuration profiles and the package completion certificate

**Status: SHIPPED** (schema SSOTs `docs/spec/schemas/profile.yaml` and
`docs/spec/schemas/completion-certificate.yaml`; writers/verifiers
`crates/tebako-cli/src/profile.rs`, `bundle.rs` and `completion.rs`).
Amends spec 16 §6 (the bundle) and spec 18 §2.2 (the contract set).
Tracks tebako#1392 (profiles) and tebako#1393 (completion certificates).
The sneakernet medium these bundles travel on (the signed media manifest,
its rollback/expiry refusals and the offline advisory refresh) is spec
50 §9 (`docs/spec/50-airgap-delta-rollback-advisory.md`); the receiving
operator's walk is `docs/airgap-appliance-runbook.md`.

## 1. Declarative configuration profiles (tebako#1392)

Air-gapped receiving processes forbid edits after delivery: CAs, jail
policy, environment defaults (mount root, jail, JIT/free-threaded knobs,
locale/TZ, no-proxy), declarative config files, offline mirror bases and
runtime line preferences must be **baked before packaging**. A profile is
the operator-authored YAML document that declares them; the bundle
renders it deterministically at create time and applies it atomically at
install.

```
tebako profile validate <profile.yaml> [--json]
tebako bundle create <name[@ver]> --output <dir> [--profile <profile.yaml>]
                   [--also <name[@ver]>]... [--config <org.yaml>]
                   [--evidence <dir>] [--archive tar.gz]
tebako bundle verify <dir|archive> [--profile-report] [--json]
tebako bundle install <dir|archive> [--prefix <dir>] [--home <dir>] [--shim-bin <path>]
tebako config show [--home <dir>] [--json]
```

(`tebako bundle <name@ver> ...` without `create` keeps working; the
`create` spelling is the explicit form.)

### 1.1 The profile document

Grammar: `docs/spec/schemas/profile.yaml` (schema 1). Validation is
fail-closed; every malformed section is a named error (exit 65) naming
the field and the remedy, an unreadable referenced file is exit 74.

- `schema_version: 1` (required; absent/other = named refusal).
- `id`: `[A-Za-z0-9._-]+` — the profile identity.
- `environment`: `map(ENV -> string)` process-environment defaults.
  Key grammar `[A-Z_][A-Z0-9_]*`; the loader-injection keys (`PATH`,
  `LD_PRELOAD`, `LD_LIBRARY_PATH`, `LD_AUDIT`, `DYLD_*`) are refused by
  name (`InvalidEnvironmentKey`). Values are single-line.
  `TEBAKO_MOUNT_ROOT` and `TEBAKO_JAIL` are admitted; a `TEBAKO_JAIL`
  string is validated with the spec 08 env grammar and may not combine
  with a structured `jail:` block (named conflict).
- `trust.extra_ca`: operator CA PEMs as bare profile-relative paths (or
  `{file, name}`). Each PEM validates at profile time (every
  `CERTIFICATE` block parses, at least one). Stored under the store's
  CA store (`home/trust/ca/<name>.pem`, read-only; spec 22 §4 Rule R4
  merges it at boot).
- `trust.anchors`: signing-key pins `{key, fingerprint?, keyid?}` — the
  public-key export is bare profile-relative; `fingerprint` (40/64 hex)
  and `keyid` (16 hex) are assertions that must match the computed
  PRIMARY identity (a mismatch is named). Pinned at
  `home/trust/<FINGERPRINT>.pub` (spec 09 §9.1 layout).
- `jail`: the spec 08 §4 YAML block (`default`, `mounts`, `network`,
  `resources`, `hardened`, `airgap`, `netns`, `argument_files`), validated
  by `tpkg::jail::HostJail::validate` and rendered into the bundle's
  `config.yaml` `jail:` section. The spec 08 §2.4 `airgap` token is
  admitted here; it composes with the dispatch-time `--airgap` /
  `TEBAKO_AIRGAP=1` mode (an airgap side caps every network grant). The
  spec 08 §2.5 tier rides the same block: `hardened: strict` (with the
  `resources.cpu_max` rate bound) and `netns: none | loopback` are
  validated by the same `HostJail::validate` and flow into the rendered
  `TEBAKO_JAIL` spec unchanged.
- `files`: `[{path, source|content, mode?, owner?}]`. `path` is a bare
  relative target (no leading slash, `..`, backslash, colon; unique);
  exactly one of `source` (bare profile-relative) or inline `content`;
  `mode` is octal permission bits (default `0644`; setuid/setgid/sticky
  refused); `owner` is declarative metadata `<user>[:<group>]`.
- `registries`: spec 04 registry refs / spec 37 book maps — offline
  mirror bases, validated through the store-config book rules; no
  default service.
- `runtime`: per-engine runtime line preferences (the store-config
  `runtimes:` shape).

### 1.2 Bundle creation with `--profile`

`stage` validates the profile before anything is staged, then:

- stages the verbatim profile at `home/profile/profile.yaml`; its sha256
  is the profile digest (`sha256`);
- stages declared files at `home/profile/files/<path>`, CAs at
  `home/trust/ca/<name>.pem`, anchors at `home/trust/<FINGERPRINT>.pub`;
- renders the profile-applied defaults into the bundle's `config.yaml`:
  `profile: {id, sha256}`, `environment:` (the profile map),
  `jail:` (the policy block), `registries:` and `runtimes:` (merged
  with the builder/overlay; the profile's environment/jail replace the
  lower layers wholesale — never a silent merge that keeps a builder
  default the profile did not declare);
- writes the additive `profile:` block into `BUNDLE.files.yaml`
  (`{id, sha256, path, files: [{path, staged, sha256, size, mode,
  owner?}], ca: [{name, staged, sha256}], anchors: [{fingerprint,
  staged, sha256}]}`) and the additive `profile: {id, sha256}` into
  `BUNDLE.yaml`;
- `--evidence <dir>` stages a local evidence directory (regular files
  only, sorted) under `home/evidence/` so the attestation inputs ride
  the integrity manifest.

Determinism: identical inputs + profile + pinned `SOURCE_DATE_EPOCH`
yield a byte-identical bundle (the profile has no wall-clock field;
every staged byte is a function of the inputs).

Store-config schema MINOR 8 adds the `environment:` (process-env
defaults), `jail:` (HostJail block) and `profile:` (`{id, sha256}`)
sections to `config.yaml`, all validated at load.

### 1.3 Verify

`bundle verify` re-validates the profile block offline: the staged
profile's sha256 equals the manifest digest and parses (schema version,
id); the manifest id equals the staged profile's id; every declared
file/CA/anchor exists at its canonical staged path with its recorded
digest (and the file's size); the staged profile's file set equals the
manifest's; `config.yaml`'s profile identity, `environment:` and
`jail:` agree with the staged profile; `BUNDLE.yaml`'s profile identity
(when present) agrees. Any disagreement fails named (exit 70,
`bundle profile: …` / `bundle integrity: …`). `--profile-report` prints
the applied profile (id, digest, env keys, jail presence, files, CAs,
anchors); `--json` emits the schema-versioned `bundle_verify_schema: 1`
document (banner on stderr).

### 1.4 Install and dispatch

`bundle install` verifies first (unchanged), then applies the profile
atomsically inside the existing staging tree before the rename/swap:

- the installed home carries `config.yaml` (profile defaults rendered),
  `home/profile/profile.yaml`, `home/profile/files/<path>` with the
  declared modes, `home/trust/ca/*.pem` and `home/trust/<FP>.pub`
  (read-only 0444);
- the journal records
  `event=profile-applied id=… sha256=… files=… ca=… anchors=…` beside
  `event=bundle-installed`;
- `TEBAKO_OFFLINE=1` is honoured trivially: install/verify construct no
  transport and make no network call.

At dispatch the shim applies the store's profile defaults:

- `environment:` keys ride the hand-off env when the operator's own env
  does not set them and no explicit per-tool `interp_env` wins; the
  operator env is never overwritten;
- `jail:` is the user-side policy composed against each payload's
  request (`effective(request, profile ∩ flags)`); flags tighten it,
  never loosen it; a trivially-open policy exports nothing (byte-
  identical legacy dispatch). `--airgap` / `TEBAKO_AIRGAP=1` (spec 08
  §2.4) rides the flag side as the `airgap` token, so it caps the
  profile's network grants and exports `TEBAKO_AIRGAP=1`; the shim
  records the composed policy through the same dispatch path.

`tebako config show [--home <dir>] [--json]` prints the store's
applied profile identity, environment defaults, jail default, defaults
pins, registries, runtime prefs, network block and staged profile
files (`config_show_schema: 1` JSON).

Exit codes: 65 malformed profile/config/flag, 70 tampered bundle or
profile, 74 I/O.

## 2. The package completion certificate (tebako#1393)

```
tebako bundle attest <bundle-dir|archive> --checklist <file.yaml>
             [--out <dir>] [--archive tar.gz] [--html]
             [--key <keyid> | --key-file <path>]
             [--pqc-key <keyid> | --pqc-key-file <path>]
tebako completion verify <certificate-dir|archive> [--anchors <path>]... [--json]
```

### 2.1 The checklist

Grammar: `docs/spec/schemas/completion-certificate.yaml` (checklist
section; schema 1). Unknown check kinds are refused by name. Each check
spec carries `kind`, `required` (default true) and the kind's fields:

| kind | fields | meaning |
|---|---|---|
| `bundle-integrity` | — | `verify_root` over the bundle (manifest + trust anchors) |
| `signature-arms` | `arms: [classical, pqc]` | the signing key(s) must serve every required arm |
| `trust-binding` | optional `keyid`, `fingerprint`, `pqc_keyid`, `pqc_fingerprint` | the signer identity binds to the checklist pins (absent = recorded only) |
| `sbom` | `path` | CycloneDX JSON (`bomFormat`, `specVersion`, `metadata.component`) |
| `advisories` | `path`, `max_age_days` | ledger YAML (validated by `tebako-advisory`) with a top-level `snapshot_date: YYYY-MM-DD`; age against `SOURCE_DATE_EPOCH` (when pinned) or today must be ≤ `max_age_days` |
| `provenance` | `path` | in-toto Statement v1 + SLSA Provenance v1 (spec 45's validator) |
| `reproducibility` | `path` | JSON verdict with `result.status: pass`, `status: pass` or `verdict: reproduced` |
| `profile-digest` | optional `sha256` | an applied profile is present and matches the pin |
| `jail-policy` | optional `require_deny_default` (default true) | the bundle config carries a jail default (deny by default when required) |
| `required-files` | `paths` | bundle-relative regular files exist |
| `required-locales` | `locales` | declared in the profile environment or staged at `home/profile/files/locales/<locale>` |
| `required-licenses` | `licenses`, optional `evidence`, `sbom` | named in the license evidence file or the SBOM components |
| `forbidden-binaries` | optional `forbid_magic`, `allow_prefixes`, `deny_names` | no ELF/Mach-O/PE header outside the allowed prefixes; deny_names globs |

Every check reports `pass` / `fail` / `skip` with a named finding. A
required check that fails refuses to emit a certificate: exit 83, the
message lists every failing check (`<kind>: <finding> (<detail>)`). An
optional check that cannot be satisfied reports `skip` and does not
block.

The attestation evidence is whatever the checklist names, kept inside
the bundle (staged with `bundle create --evidence <dir>` or placed
before the manifest is written) so every claim is pinned by the bundle's
integrity manifest. The base evidence (`BUNDLE.yaml`, the integrity
manifest, `config.yaml`, the applied profile) always rides the
certificate. A reference preset ships at
`templates/checklists/govt.yaml`; the auditor's walk is
`docs/airgap-govt.md`.

### 2.2 The certificate directory

```
<out>/
  completion.json                    the schema-versioned manifest
  completion.json.sha256             per-asset sidecar (coreutils grammar)
  COMPLETION.txt                     deterministic human summary
  COMPLETION.txt.sha256
  COMPLETION.html (+ .sha256)        optional (--html)
  evidence/bundle/<bundle-relpath>   embedded evidence copy (+ .sha256 sidecar)
  signatures/<cert-relpath>.asc      classical detached arm
  signatures/<cert-relpath>.pqc.asc  PQC detached arm (when the key serves one)
```

- Signing is mandatory: a completion certificate is always signed.
  Arms cover `completion.json`, `COMPLETION.txt` (+ HTML), every evidence
  copy, every sidecar. The signing lane is `tebako-pkg::sign` (the one
  OpenPGP lane; dual-mode composite keys or `--pqc-key`).
- No monolith checksum file: every asset carries its own `.sha256`
  sidecar (`<sha256>  <basename>\n`).
- `completion.json` is JSON (tebako-json deterministic form, trailing
  newline), schema `completion_certificate_schema: 1`, recording
  `generated_at` (`reproducible_stamp`: `SOURCE_DATE_EPOCH` when pinned,
  else wall clock), generator, checklist (id, sha256, required_arms,
  trust_binding pins), bundle identity (payload/version/platform/tebako,
  manifest_sha256, descriptor_sha256, files, profile), signer (keyid +
  uppercase fingerprint; pqc_* when a PQC arm was emitted), every check
  row, every evidence row, the human summary digest, the signature arms
  and per-asset sidecars.
- `--archive tar.gz` packs the certificate deterministically (sorted
  entries, mtime = `SOURCE_DATE_EPOCH` (0 when unset), uid/gid 0, gzip
  mtime 0); two attestations of the same inputs with pinned
  `SOURCE_DATE_EPOCH` are byte-identical.

### 2.3 Verification (`tebako completion verify`)

Strictly offline: no transport, no network-config lookup, no store
stamp. Accepts a certificate directory or a `.tar.gz` archive.

1. **Manifest** — `completion.json` exists, parses, declares schema 1,
   `signed: true`, and its typed structure is valid; unexpected files,
   symlinks and undeclared files fail named; missing declared files fail
   named.
2. **Evidence** — every evidence copy exists, matches its recorded
   sha256 and size; its sidecar exists, is well-formed and names the
   exact digest; the human summary (+ HTML) digest and sidecar match;
   `completion.json.sha256` matches the manifest bytes.
3. **Bundle bindings** — `bundle.manifest_sha256` and
   `bundle.descriptor_sha256` equal the embedded `BUNDLE.files.yaml`
   and `BUNDLE.yaml` digests; when a profile is recorded, its digest
   equals the embedded `home/profile/profile.yaml` digest.
4. **Checks** — every check row is `pass` or optional `skip`; any
   `fail` row, or a required row that is not `pass`, fails named.
5. **Signatures** — every required target (manifest, human summary,
   evidence copies, sidecars) carries a classical arm; a PQC arm is
   required when the signer records `pqc_keyid` or the checklist
   required the `pqc` arm. Arms verify cryptographically against the
   trusted keyring: embedded roots + `$TEBAKO_HOME` keyring/pins +
   `--anchors <file-or-dir>` public-key exports. Untrusted is exit 72;
   invalid/absent is exit 71; an arm's keyid must equal the signer's.
6. **Trust binding** — the classical arm's issuer fingerprint equals
   the recorded signer fingerprint; a PQC arm's issuer fingerprint
   equals the recorded `pqc_fingerprint`; any pins recorded from the
   checklist (`keyid`/`fingerprint`/`pqc_*`) must match.

`--json` prints the `completion_verify_schema: 1` document on stdout
(banner on stderr) with `target`, `verified`, `checklist_id`, counts,
`signer`, `arms[]` (path, arm, keyid, covers, state) and `check_rows[]`.
Exit codes: 0 OK, 64 usage, 65 malformed checklist/certificate, 71
signature, 72 untrusted, 74 I/O, 83 completion finding.

### 2.4 Named findings

`evidence-missing`, `evidence-digest-mismatch`, `evidence-size-mismatch`,
`sidecar-missing`, `sidecar-malformed`, `sidecar-mismatch`,
`human-summary-missing`, `human-digest-mismatch`, `unexpected-file`,
`signature-arm-missing`, `signature-arm-unavailable`,
`signature-keyid-mismatch`, `signature-invalid`, `signature-untrusted`,
`sbom-malformed`, `advisory-snapshot-malformed`,
`advisory-snapshot-undated`, `advisory-snapshot-stale`,
`advisory-snapshot-future`, `provenance-malformed`,
`reproducibility-failed`, `profile-missing`, `profile-digest-mismatch`,
`jail-default-missing`, `jail-default-open`, `required-file-missing`,
`required-locale-missing`, `required-license-missing`,
`forbidden-binary`, `forbidden-binary-name`, `trust-keyid-mismatch`,
`trust-fingerprint-mismatch`, `trust-pqc-keyid-mismatch`,
`trust-pqc-fingerprint-mismatch`, `bundle-manifest-mismatch`,
`bundle-descriptor-mismatch`, `check-failed`, `check-not-passed`.

## 3. Evidence and conformance

- `crates/tebako-cli/src/profile.rs` — profile grammar validation and
  `config show`.
- `crates/tebako-cli/src/bundle.rs` — `--profile` rendering, the
  manifest profile block, verify + install application, `--evidence`.
- `crates/tebako-shim/src/config.rs` + `dispatch.rs` — store-config
  minor 8 (`environment:`, `jail:`, `profile:`), dispatch application.
- `crates/tebako-cli/src/completion.rs` — checklist evaluation,
  certificate writer, offline verifier, deterministic archive.
- `crates/tebako-cli/tests/profile.rs` — profile validation, profile
  bundle create → verify → install on a fresh offline home; dispatch
  visibility of env/jail/config/CA; tamper cases; determinism.
- `crates/tebako-cli/tests/completion.rs` — attest + verify on a real
  profile bundle offline; every tamper/missing case (signature, digest,
  stale advisory snapshot, missing SBOM, wrong trust fingerprint,
  missing PQC arm) fails named with its exit code.
- `templates/checklists/govt.yaml` — the reference government receiving
  checklist; `docs/airgap-govt.md` — the auditor's walk.
