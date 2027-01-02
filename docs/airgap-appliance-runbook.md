# Air-gap appliance runbook — sneakernet update and advisory refresh

The operator's step-by-step walk for updating an air-gapped appliance
from a USB medium and refreshing its advisory/VEX state, verifying the
medium offline before anything is imported. Normative details live in
spec 50 §9 (`docs/spec/50-airgap-delta-rollback-advisory.md`) and the
schema card is `docs/spec/schemas/medium-manifest.yaml`.

The appliance is a host with tebako installed and no network. The
**connected host** has the signing key and can reach the registries; the
**medium** is a directory on a USB stick that travels between them.

## 0. One-time setup on the appliance

Copy the publisher's public key onto the appliance and import it into
the trusted keyring (this is the trust input every verification on the
medium lane uses):

```sh
tebako keys import publisher.asc
```

Set the environment for every command below so nothing reaches for the
network:

```sh
export TEBAKO_OFFLINE=1
export TEBAKO_AIRGAP=1
```

## 1. On the connected host: build the update artifacts

A bundle for the target release, a delta from the installed release, and
an advisory snapshot for the installed set:

```sh
# 2.8.y bundle (deterministic: pin SOURCE_DATE_EPOCH when you need a reproducible stamp)
tebako bundle create metanorma@2.8.y --output bundle-2.8.y

# the minimal delta from the installed 2.8.x bundle to 2.8.y
tebako bundle delta bundle-2.8.x bundle-2.8.y \
    --output delta-2.8.x-2.8.y --key <signing-keyid>

# the advisory / VEX snapshot, revision N (monotonic — N must exceed the
# revision the appliance last accepted)
tebako advisory bundle --ledger advisories/advisory-ledger.yaml \
    --max-age 30 --revision N --out advisory-rN --key <signing-keyid>
```

Deltas are always dual-signed (classical + PQC); the key must be
dual-mode or you must pass `--pqc-key`/`--pqc-key-file`.

## 2. On the connected host: build the medium

```sh
tebako bundle medium delta-2.8.x-2.8.y advisory-rN \
    --output /Volumes/USB/medium-rN \
    --revision M --max-age 30 --key <signing-keyid>
```

- `--revision M` is the medium's monotonic revision (omit it and tebako
  uses the host's accepted revision + 1, or 1 for a first medium).
- `--expires <rfc3339>` or `--max-age <days>` is REQUIRED — a medium
  manifest always carries an expiry, and an expired manifest is refused
  on the appliance.
- The command writes `MEDIUM.yaml` + `signatures/MEDIUM.yaml.asc` +
  `signatures/MEDIUM.yaml.pqc.asc` beside the media files and journals
  `event=medium-produced`.

Record the manifest digest from the output (`manifest sha256:…`) and
hand it to the appliance operator **out of band** (a phone call, a
signed e-mail, the printed value on the shipping note):

```sh
tebako bundle verify /Volumes/USB/medium-rN --print-digest-banner
```

```
-----BEGIN TEBAKO MEDIUM DIGEST-----
medium sha256:<manifest digest>
revision M
expires 2027-02-01T00:00:00Z
files 2
signer <keyid>
-----END TEBAKO MEDIUM DIGEST-----
```

That six-line block is the **small-metadata channel**: it is short enough
to print on the shipping note or encode as a QR code, and it carries
exactly what the appliance operator needs to compare (`revision`,
`expires`, `medium sha256:…`, the file count and the signer keyid) —
nothing from the large medium has to travel out of band.

## 3. On the appliance: verify the medium offline

Mount the USB stick and run:

```sh
tebako bundle verify /media/usb/medium-rN --print-digest-banner
```

What it checks, in order (spec 50 §9.2):

1. `MEDIUM.yaml` parses (schema 1, safe unique paths, at least one file);
2. both signature arms verify against the appliance's trusted keyring;
3. every listed media file hashes to its pinned sha256 and size;
4. the medium carries exactly its listed files (no stray file, no
   symlink);
5. the manifest is not past its `expires`;
6. the `revision` is not lower than the revision the appliance already
   accepted, and the same revision does not carry a different manifest
   digest.

Only when all six pass does the appliance record the accepted revision
in `$TEBAKO_HOME/medium-state.yaml` (and journal
`event=medium-accepted`).

**Compare the banner against the value you received out of band.** If
the two `medium sha256:` lines differ, stop — do not import anything.

### Refusals you may see (each is a named error with its own exit code)

| exit | what it means | what to do |
|---:|---|---|
| 65 | malformed manifest, or a usage mistake | the medium was built wrong; rebuild it |
| 70 | a media file is missing, tampered or resized, or an unlisted file is on the medium | treat the medium as suspect; rebuild and re-carry |
| 71 | an arm is missing, tampered or untrusted (or the manifest was edited) | the medium did not come from the trusted publisher; stop |
| 84 | the manifest is EXPIRED | rebuild the medium with a fresh expiry and re-carry it |
| 85 | ROLLBACK (older revision) or REPLAY (same revision, different manifest) | the medium is older than what this appliance already accepted — do not import; carry the newer medium |

A refusal never advances the recorded revision: the appliance stays on
the revision it had accepted.

## 4. On the appliance: apply the update offline

The imported delta archive and advisory archive are the medium's own
files; apply them directly:

```sh
# the delta: the appliance's TEBAKO_HOME is the installed target
tebako bundle upgrade "$TEBAKO_HOME" /media/usb/medium-rN/delta-2.8.x-2.8.y.tar.gz

# the advisory / VEX refresh
tebako advisory apply /media/usb/medium-rN/advisory-rN.tar.gz --offline
tebako advisory verify
```

- The delta carries a rollback snapshot, so a bad upgrade is reversible
  with one verb: `tebako bundle rollback "$TEBAKO_HOME"`.
- `advisory apply` enforces the same monotonic revision rule as the
  medium: a snapshot bundle whose revision is older than the applied one
  is refused by name (85, `advisory rollback refused`) and changes
  nothing.
- `advisory verify` checks the applied snapshot's digests, its
  mechanical VEX derivation and its freshness window by name (84 when
  stale).

A full bundle (when no delta applies — a new minor line, or an appliance
that missed several updates) is imported the same way:

```sh
tebako bundle upgrade "$TEBAKO_HOME" /media/usb/medium-rN/bundle-2.8.y.tar.gz
```

## 5. On the appliance: read the refreshed state through the policy gate

The compliance bundle is verified as before (its own embedded snapshot
still has to be self-consistent). To make the policy gate reflect the
refreshed advisories the appliance just applied, point it at the applied
snapshot:

```sh
tebako-verify policy bundle-compliance/ --require-signed --require-no-affected \
    --advisories "$TEBAKO_HOME/advisories" --json
```

- `--advisories` accepts the applied snapshot directory
  (`$TEBAKO_HOME/advisories`) or its `advisory-ledger.yaml`.
- The refreshed derivation is re-run against the bundle's own SBOM
  inventory with the one mechanical VEX derivation (spec 45 §5); the
  `advisory_refresh` check and the `advisory_refresh` block in the JSON
  document name its counts, and `--require-no-affected`,
  `--max-affected` and `--require-clean-vex` evaluate the refreshed
  counts.
- No network, no rebuild of the compliance bundle.

## 6. Record the receipt

Journal the acceptance on your side (spec 40): append the banner block
and the `tebako bundle verify` exit code to the appliance's change
record. The appliance's own journal carries:

```
event=medium-accepted revision=<M> files=<n> expires=<ts> manifest=sha256:<digest> source=<medium path>
event=bundle-upgrade name=<payload> version=<ver> mode=home via=delta …
event=advisory-applied ledger_entries=<n> vex_statements=<n> … revision=<N>
```

## 7. Quick reference

```sh
# connected host
tebako bundle create <payload@ver> --output bundle-<ver>
tebako bundle delta <old-bundle> <new-bundle> --output delta-<old>-<new> --key <keyid>
tebako advisory bundle --ledger <ledger.yaml> --max-age <days> --revision <N> --out advisory-r<N> --key <keyid>
tebako bundle medium <artifact>... --output <dir> (--expires <rfc3339> | --max-age <days>) \
    [--revision <M>] --key <keyid>
tebako bundle verify <medium> --print-digest-banner

# appliance (TEBAKO_OFFLINE=1 TEBAKO_AIRGAP=1)
tebako bundle verify <medium> --print-digest-banner
tebako bundle upgrade "$TEBAKO_HOME" <medium>/delta-*.tar.gz     # or bundle-*.tar.gz
tebako bundle rollback "$TEBAKO_HOME"                            # undo the last upgrade
tebako advisory apply <medium>/advisory-r*.tar.gz --offline
tebako advisory verify [--max-age <days>]
tebako-verify policy <compliance-bundle> --advisories "$TEBAKO_HOME/advisories" \
    [--require-signed] [--require-no-affected] [--max-affected <n>] [--json]
```

Exit codes on this lane: 0 ok · 65 usage/malformed manifest · 70 media
file integrity/completeness · 71 signature · 74 I/O · 84 expired or
stale · 85 rollback/replay refused.
