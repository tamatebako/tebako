# Air-gap government receiving: profiles, bundles and completion certificates

This guide walks the **issuing** engineer (who prepares the bundle) and the
**receiving auditor** (who verifies it on the isolated host) through the
two air-gap surfaces added in spec 48 (tebako#1392, tebako#1393):

- a declarative **configuration profile** baked into the bundle at create
  time and applied atomically at install;
- a signed **package completion certificate** produced from a checklist,
  re-verifiable offline on a fresh machine.

Normative detail: `docs/spec/48-airgap-profiles-and-completion.md`,
schemas `docs/spec/schemas/profile.yaml` and
`docs/spec/schemas/completion-certificate.yaml`.

## 1. Issuing side (connected host)

### 1.1 Write the profile

```yaml
# org-airgap.yaml
schema_version: 1
id: org-airgap
environment:
  TEBAKO_MOUNT_ROOT: /__tfs__
  LANG: en_US.UTF-8
  TZ: UTC
  NO_PROXY: "*.internal,localhost"
  RUBY_YJIT_ENABLE: "1"
trust:
  extra_ca:
    - corp-root.pem                 # bare path relative to this profile file
  anchors:
    - key: signer.pub
      fingerprint: "<40 or 64 hex, optional assertion>"
jail:
  default: deny
  mounts:
    - host: $HOME/work
      mount: /work
      access: ro
files:
  - path: etc/fontconfig/fonts.conf
    source: fonts.conf
    mode: "0644"
  - path: skel/config.yaml
    content: |
      defaults: {}
    mode: "0600"
registries:
  - file:///srv/mirror/tpkg-registry.yaml
runtime:
  ruby:
    version: "3.3.5"
    tebako: "0.0.1"
```

Validate fail-closed before packaging:

```console
$ tebako profile validate org-airgap.yaml
tebako profile validate: OK — profile org-airgap (sha256 …), 5 environment default(s), jail declared, 2 file(s), 1 CA(s), 1 anchor(s), 1 registry(ies), 1 runtime line(s)
```

Malformed sections exit 65 naming the field; a missing referenced file
exits 74.

### 1.2 Prepare the evidence directory

The checklist names evidence files inside the bundle. Stage them with
`bundle create --evidence <dir>` (they land under `home/evidence/` and
are pinned by the bundle's integrity manifest):

```
evidence/
  sbom.cdx.json            CycloneDX 1.6 SBOM
  advisory-ledger.yaml     cve-ledger schema 1 + top-level snapshot_date: YYYY-MM-DD
  provenance.intoto.json   in-toto Statement v1 / SLSA Provenance v1
  reproducibility.json     verdict with result.status: pass (or verdict: reproduced)
  licenses.txt             one license identifier per line
```

`advisory-ledger.yaml` must carry a top-level `snapshot_date: YYYY-MM-DD`;
the checklist's `max_age_days` is measured against `SOURCE_DATE_EPOCH`
when pinned, else the wall clock.

### 1.3 Create the bundle

```console
$ SOURCE_DATE_EPOCH=1798761600 tebako bundle create app@1.0 \
    --output app-bundle --profile org-airgap.yaml \
    --evidence evidence/ --archive tar.gz
```

The bundle carries `home/profile/profile.yaml` (verbatim), the staged
profile files, the CA store (`home/trust/ca/*.pem`), the pinned trust
anchors (`home/trust/<FP>.pub`), the profile-applied `config.yaml`, the
evidence tree, and the integrity manifest whose `profile:` block pins the
profile identity (`{id, sha256, files, ca, anchors}`). Identical inputs +
profile + pinned `SOURCE_DATE_EPOCH` produce byte-identical archives.

Verify the produced bundle:

```console
$ tebako bundle verify app-bundle.tar.gz --profile-report
tebako bundle verify: OK — 42 files, payload app 1.0, runtimes 1, profile org-airgap (sha256 <12>)
  profile: org-airgap (sha256 <64>)
  environment: 5 default(s) [LANG, NO_PROXY, RUBY_YJIT_ENABLE, TEBAKO_MOUNT_ROOT, TZ]
  jail default: declared
  files: 2 [etc/fontconfig/fonts.conf, skel/config.yaml]
  ca: 1 [corp-root]
  anchors: 1 [<FP>]
```

`--json` emits `bundle_verify_schema: 1` for automation.

### 1.4 Attest the bundle

Sign with the authority's releasing key (dual-mode composite key, or a
classical key plus `--pqc-key`/`--pqc-key-file`):

```console
$ SOURCE_DATE_EPOCH=1798761600 tebako bundle attest app-bundle.tar.gz \
    --checklist templates/checklists/govt.yaml \
    --out app-completion --archive tar.gz \
    --key-file signing.key
```

Any required checklist item that cannot be satisfied refuses attestation
with exit 83, naming every failing check (`sbom: evidence-missing (...)`,
`advisories: advisory-snapshot-stale (...)`, …). A required PQC arm with
a key that cannot serve one fails `signature-arm-unavailable`.

The certificate directory contains:

```
completion.json (+ .sha256)        the manifest: checklist, bundle, signer, checks, evidence, arms
COMPLETION.txt (+ .sha256)         the human summary (deterministic)
evidence/bundle/… (+ sidecars)     embedded copies of every referenced evidence file
signatures/…asc | .pqc.asc         classical and PQC detached arms
```

## 2. Receiving side (isolated host)

### 2.1 Install the bundle

Copy the bundle archive and the signer's public key across the air gap,
then:

```console
$ tebako bundle verify app-bundle.tar.gz
$ tebako bundle install app-bundle.tar.gz --home /srv/tebako-home --shim-bin /opt/tebako/bin/tebako-shim
$ tebako config show --home /srv/tebako-home
```

No network call happens in verify/install (`TEBAKO_OFFLINE=1` is honoured
trivially). Install stages the whole tree and swaps it atomically; the
journal records `event=profile-applied` and `event=bundle-installed`.
The installed `config.yaml` carries `profile`, `environment`, `jail`,
`registries` and `runtimes`; dispatches through the installed shims
export the profile environment defaults (unless the operator's own env
sets them) and compose the profile jail default with the payload's
request.

### 2.2 Verify the completion certificate

```console
$ tebako completion verify app-completion.tar.gz --anchors signer.pub
tebako completion verify: OK — app-completion.tar.gz, checklist govt, 13 check(s) passed, 5 evidence file(s), signer <keyid> (fingerprint <fp>) + pqc <pqc-keyid>, N signature arm(s) verified
```

`--anchors` accepts a public-key file or a directory of them; the trusted
keyring is `$TEBAKO_HOME`'s keyring + pins + embedded roots + the anchors.
Add `--json` for `completion_verify_schema: 1`.

### 2.3 What the auditor checks

1. `completion verify` prints `OK`, the expected checklist id, the
   signer keyid/fingerprint matching the authority's out-of-band known
   key, and the PQC arm when the checklist requires one.
2. `COMPLETION.txt` lists every check row with its detail and every
   evidence digest.
3. Each evidence copy beside the certificate hashes to its recorded
   sha256 (sidecar grammar `<sha256>  <basename>`); the embedded
   `BUNDLE.files.yaml` digest equals `bundle.manifest_sha256`.
4. Any tamper fails by name and exit code: removed/adjusted evidence
   copy (`evidence-digest-mismatch`), tampered sidecar (`sidecar-mismatch`),
   forged signature (`signature-invalid`), missing PQC arm
   (`signature-arm-missing`), untrusted signer (`signature-untrusted`,
   exit 72), wrong pinned trust fingerprint (`trust-fingerprint-mismatch`),
   a failing check row (`check-failed`) — all exit 83 unless stated.

## 3. Reference files

- `templates/checklists/govt.yaml` — the reference checklist preset.
- `docs/spec/48-airgap-profiles-and-completion.md` — normative spec.
- `docs/spec/schemas/profile.yaml`,
  `docs/spec/schemas/completion-certificate.yaml` — grammars.
