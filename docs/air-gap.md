# Air-gap mode and run receipts

This page is the operator's guide to the enforced air-gap mode
(`tebako run --airgap` / `TEBAKO_AIRGAP=1`), sealed run receipts, and
the offline auditor report (`tebako audit report`). Normative details
live in spec 08 §2.4 (the jail's airgap policy) and spec 40 §4.6 /
§5.5 (the receipt and the report).

## Enforced air-gap mode

Turn it on per run with `--airgap`, or for a whole environment with
`TEBAKO_AIRGAP=1` (boolean grammar `1/true/yes/on`, `0/false/no/off`;
anything else is a named error):

```sh
tebako run ./package.tpkg --airgap -- --input data.csv
TEBAKO_AIRGAP=1 tebako run ./package.tpkg
```

What it does:

- **Denies every network operation for the payload.** The preload shim
  refuses `socket(AF_INET|AF_INET6|AF_PACKET)` with `EPERM` before the
  kernel creates it (`event=jail-deny family=inet op=socket`) and the
  connect/send family denies every outbound peer regardless of the
  filesystem default or any package `network:` request. The kernel-
  hardened tier (`hardened=kernel` on Linux) maps the same mode to its
  seccomp socket deny-all arm. A malformed `TEBAKO_AIRGAP`, or an
  `airgap` + `net:` grant conflict, fails by name (exit 73 loader-side,
  64 CLI) — never a silent partial policy.
- **Refuses every store download, install or registry action in the
  CLI.** `install`, `update-registries`, `add-registry`, `press`,
  `publish`, `self-update`, `cache seal` and the registry network probes
  exit 64 with the named air-gap refusal; the in-process HTTP gate
  (`tebako-http`) refuses any fetch with `AirgapDenied`. A cached runtime
  still runs (`run` is cache-only).
- **Exports the contract env.** The child sees `TEBAKO_JAIL` carrying the
  `airgap` token (e.g. `open;airgap`, or your `--jail` policy plus
  `;airgap`) and `TEBAKO_AIRGAP=1`.
- **Records a sealed run receipt** (below).

## Sealed run receipts

Every `--airgap` run writes one `event=run-receipt` journal line; pass
`--receipt` on a normal run to record the same receipt without the
air-gap policy:

```
<ts> event=run-receipt argv=["app","--flag"] package=/opt/app package_sha256=… package_bytes=…
     runtime_ref=ruby@3.4.2 runtime_sha256=… jail=open;airgap jail_sha256=…
     profile=- profile_sha256=- exit_code=0 stdout_sha256=… stdout_bytes=12
     stderr_sha256=… stderr_bytes=0 airgap=true key=<keyid> sig=<hex>
```

It binds the payload argv, package digest/size, runtime ref and locked
digest, the effective jail policy digest, the hardened profile digest
when applied, the exit code, and the sha256 + byte counts of stdout and
stderr. The record is signed with the press-local key over the canonical
`tebako-run-receipt-v1` payload, and the journal is then sealed with the
same writer `tebako audit --seal` uses — the receipt is anchored by
construction and the audit chain covers it. `TEBAKO_SIGN=0` opts out
loudly; if the receipt cannot be written or sealed, the command fails
with the named IO error (74) rather than pretending success.

## The offline auditor report

```sh
tebako audit report --format json --anchor anchor.log --out report.json \
    --key <keyid> [--pqc-key <keyid>]
tebako audit report --format html --anchor anchor.log --out report.html
tebako audit report --format txt  --anchor anchor.log
tebako audit report verify report.json
```

The report reads one journal — no network — and lists:

- every run receipt (argv, digests, exit code, output digests, airgap
  flag, signature state verified against the local trusted keyring);
- installs, upgrades, and signature/trust verifications;
- the distinct policy hashes observed;
- the anchor status: with `--anchor <log>` it verifies the journal
  against the anchored checkpoints without trusting the local seal file
  (otherwise it uses the local seal when present, else reports
  `unsealed`).

A tampered journal still produces the report, with `anchor.outcome =
"tampered"` and the named finding (`altered`, `removed`, `anchor-*`),
and the command then exits 80 (71 for the anchor-signature class) with
the finding named on stderr.

Signing: with `--key`/`--key-file` (and optionally `--pqc-key` /
`--pqc-key-file`, or the signing key's own composite arm) the report is
signed classical (`report.json.asc`) and PQC (`report.json.pqc.asc`)
through the same signing lane as `tebako sign`, beside a
`report.json.sha256` sidecar. Without `--out` signing is refused; without
a key the report is emitted UNSIGNED, loudly. `tebako audit report verify
<file>` re-checks the sidecar digest (mismatch → exit 80, named
`tampered`) and both signature arms (untrusted/invalid → exit 71)
entirely offline.

### What the report proves — and what it does not

Proved (and restated in every report's `proved[]` / `not_proved[]`):

- the listed records match the verified chain/seal or the anchored
  checkpoints the report checked against;
- each signed run receipt's signature verifies against the host's
  trusted keyring under its canonical payload;
- the listed runs bind argv, package/runtime digests, policy/profile
  digests, exit code and stdout/stderr digests; the installs, upgrades
  and verification rows are the matching journal records in file order.

Not proved:

- an unsealed or unsigned journal can be rewritten and re-sealed by
  anyone with write access to the host — integrity holds only against
  the anchor/seal actually verified;
- the journal records tebako-surface decisions, not payload behaviour
  outside an interposed or jailed surface (statically linked binaries
  and raw syscalls are the documented jail boundary);
- host clock correctness, host/key compromise, and side effects on
  channels other than stdout/stderr.

## Related

- Spec 08 §2.4 — the jail's `airgap` policy token and enforcement.
- Spec 40 §4.6 / §5.5 — sealed run receipts and the auditor report.
- Spec 48 — air-gap configuration profiles and package completion
  certificates (`tebako profile validate`, `tebako bundle create
  --profile`, `tebako bundle attest`, `tebako completion verify`). A
  profile's `jail:` block admits the `airgap` token, so a pre-packaged
  policy and `--airgap`/`TEBAKO_AIRGAP=1` compose by intersection; the
  `docs/airgap-govt.md` checklist's `jail-policy` and `profile-digest`
  checks bind the applied profile into the completion certificate.
