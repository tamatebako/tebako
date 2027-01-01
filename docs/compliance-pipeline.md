# The compliance pipeline — feeds → CSAF/VEX → Article 14 → SBOM diff → policy gate

The CRA pack (`docs/cra-compliance.md`), the CSAF 2.0 / OpenVEX exports
and `tebako-verify policy` existed as separate lanes. This guide is the
continuous loop that drives them from feeds: ingest advisories, match
them to what you ship, emit the standard serializations, keep the
Article 14 clock, diff the SBOMs of two releases, and gate a release on
the conditions you declare.

Normative text: spec 53 §3.1 (SBOM diff), §4.1 (one-command
CSAF + OpenVEX emission), §4.2 (feed ingestion) and §5 (the policy
summary's requirements); spec 45 §13 (Article 14 records).

```
        feeds (OSV / GHSA / NVD / CSAF 2.0 / CISA KEV)
                          │
                          ▼
   tebako-advisory watch ── pins (declared closure) ── ledger (seen-CVE)
                          │                                   │
                          │  known-exploited matches (KEV)    │
                          ▼                                   ▼
              Article 14 incident record        tebako-advisory export
              (incidents.yaml)                  ├─ csaf.json  (CSAF 2.0 VEX)
                          │                     └─ vex.json   (OpenVEX 0.2.0)
                          ▼                           │
   tebako compliance bundle  ◄──────────────────────── ┘
              │   (sbom.cdx.json + vex.json + csaf.json + advisories)
              ▼
   tebako compliance cra  ── product.yaml + incidents.yaml ──► CRA pack
              │                                   article-14/timeline.yaml
              │                                   article-14/csaf.json
              │                                   article-14/vex.json
              ▼
   tebako-verify policy <pack> --require-* ──► allow (0) / deny (83)
              │
              └── tebako sbom diff <old.cdx.json> <new.cdx.json>   (release N-1 → N)
```

## 1. Watch the feeds

```
tebako-advisory watch --pins security/vendored-crypto.yaml \
                      --ledger security/seen-cve-ledger.yaml \
                      --feed feeds/osv-botan.json \
                      --feed feeds/csaf-botan.json \
                      --feed feeds/cisa-kev.json \
                      --offline \
                      --ledger-out out/advisory-ledger.yaml \
                      --findings-out out/findings.json \
                      --exploited-out out/exploited.json
```

- `--feed` accepts a local path, a `file://` URL, or online an
  `http(s)://` URL fetched in-process (ureq + rustls with the bundled
  roots — no `curl`, no shell-out). `--offline` refuses every URL by
  name; pass the fetched documents as files.
- Five feed shapes are understood and refused by name when malformed:
  OSV JSON, GHSA (REST list), NVD CVE API 2.0, **CSAF 2.0**
  (`document.csaf_version: 2.0`) and the **CISA KEV** catalogue
  (`vulnerabilities[].cveID`).
- CSAF advisories are matched by purl (`pkg:gem/nokogiri@1.18.9` → the
  `nokogiri` pin at 1.18.9). Only `product_status.known_affected`
  creates an affected range; `fixed` supplies the fixed versions; another
  producer's `known_not_affected` never marks your pin unaffected.
- CISA KEV is a **known-exploited signal keyed by CVE id** — it carries
  no version ranges. `watch` intersects it with the matched advisories'
  ids and reports each match in `--exploited-out`
  (`tebako_kev_schema: 1`: id, component, pin, status, `date_added`).
  Handing a KEV catalogue to `scan` is a named refusal — it is never an
  affected-range source.
- The ledger is appended, never rewritten: entries the feeds no longer
  carry stay as seen evidence (`update_ledger`).

## 2. Emit CSAF 2.0 + OpenVEX from one ledger

```
tebako-advisory export --ledger out/advisory-ledger.yaml \
                       --sbom sbom.cdx.json --out out/export \
                       [--as-of 2027-01-15T08:00:00Z]
```

`out/export/csaf.json` is the CSAF 2.0 VEX profile document
(`document.category: csaf_vex`, `csaf_version: 2.0`) and `out/export/vex.json`
is the OpenVEX 0.2.0 document over the same inventory (the SBOM's
`metadata.component` plus every `components[]` entry). One ledger, one
status mapping, two standard serializations — the same pair the
compliance bundle carries (`tebako compliance bundle`).

`tebako-advisory csaf` still emits the CSAF document alone when you want
only that one. Both are deterministic: a pure function of the ledger,
the SBOM and the as-of stamp.

## 3. Keep the Article 14 clock

```
tebako-advisory timeline --incidents incidents.yaml --out out/article-14 \
                         [--as-of 2027-01-15T08:00:00Z]
#  ≡ tebako advisory timeline --incidents incidents.yaml --out out/article-14
```

`out/article-14/timeline.yaml` (`schema_version: 1`) is the record; the
clock starts at `awareness_at`: early warning within **24 h**,
vulnerability notification within **72 h**, final report within **14 d**.
Each deadline row is `met`, `late`, `pending` or `missed` at the as-of
stamp. A missed or late row is the named finding
(`article14-early-warning-missed`, `-notification-missed`,
`-final-report-missed`) and exits **84** — keep the record as evidence.
`csaf.json` and `vex.json` for the incident ride beside the timeline.

The same records ride into the CRA pack (`tebako compliance cra
--incidents incidents.yaml` → `article-14/`), whose re-verification
re-derives every deadline and status offline
(`tebako_advisory::recheck_timeline`).

## 4. Diff two releases' SBOMs

```
tebako sbom diff release-2.8.114.cdx.json release-2.8.115.cdx.json [--json]
```

Names every component **added**, **removed** and **changed** between the
two documents, with its SHA-256 digest (`changed` names both `before`
and `after`); `--json` prints the `sbom_diff_schema: 1` document.
Differences are data: the command exits **0** with or without
differences; only a malformed document (65) or a usage slip (64) fails.

## 5. Gate the release on the policy summary

```
tebako-verify policy compliance-pack-dir [--anchors <file|dir>] \
      --require-csaf --require-vex --require-clean-vex \
      --require-timeline-closed \
      --out policy.json [--json]
```

The bundle's own verification always runs first and is always required
(`bundle_integrity`); each declared requirement adds one named check.
The requirements relevant to a release gate:

| flag | check | denies when |
|---|---|---|
| `--require-no-affected` / `--max-affected <n>` | `require_no_affected` / `max_affected` | the derived VEX marks any statement `affected` (or more than `n`) |
| `--require-clean-vex` | `require_clean_vex` | any `affected` or `under_investigation` statement |
| `--require-vex` | `require_vex` | the bundle's VEX carries 0 statements (no VEX coverage at all) |
| `--require-timeline-closed` | `require_timeline_closed` | the target is not a CRA pack, or any Article 14 deadline row is not `met` |
| `--max-timeline-open <n>` | `max_timeline_open` | more than `n` Article 14 deadline rows are open (`pending` / `late` / `missed`) |

`decision` is `allow` (exit **0**) or `deny` (exit **83**); every deny
reason names the condition and the observed count, e.g.
`require_timeline_closed: 3 of 3 Article 14 deadline row(s) are not met
(open timeline: pending, late or missed)`. The timeline counts come from
the pack's re-verified `article-14/timeline.yaml`
(`observations.timeline`).

## 6. Offline verification path

Everything above is offline by construction, and every artifact is
verifiable by `tebako-verify` on a host with no network:

```
# a compliance bundle (or its archive)
tebako-verify compliance <bundle-dir|bundle.tar.gz> --anchors <keys>

# a CRA pack — re-verifies the embedded bundle, the requirement map, the
# declaration, the CE checklist and re-derives the Article 14 timeline
tebako-verify compliance <cra-pack-dir> --anchors <keys>

# the policy gate over the same target
tebako-verify policy <cra-pack-dir> --anchors <keys> \
    --require-csaf --require-timeline-closed --json --out policy.json

# the Article 14 record alone
tebako-advisory timeline --incidents incidents.yaml --out /tmp/article-14 --as-of <rfc3339>
```

No wall clock is consulted: the as-of stamp is `--as-of`, the pinned
`SOURCE_DATE_EPOCH`, or the wall clock — and every emitted timestamp is
a pure function of it.

## 7. The scheduled run

`.github/workflows/compliance-pipeline.yml` (weekly, `workflow_dispatch`)
is the **fixture dry run**: the checkout's `fixtures/compliance-pipeline/`
carries a CSAF 2.0 advisory, the CISA KEV catalogue, the declared pins,
two SBOMs and the Article 14 incident record for one new CVE
(`CVE-2027-14590`). The run pins `SOURCE_DATE_EPOCH=1800000000`
(2027-01-15T08:00:00Z), runs the watcher `--offline`, emits the
CSAF + OpenVEX pair, the Article 14 timeline and the SBOM diff, and runs
the scheduled-run-equivalent integration test
(`crates/tebako-cli/tests/compliance_pipeline.rs`) whose policy gate
denies on the affected component, the missing VEX coverage and the open
timeline — and allows inside the declared bounds. No configured secret
is required: only the workflow's own `GITHUB_TOKEN` for checkout and the
vcpkg baseline.

To run the live variant locally, drop `--offline` and pass feed URLs;
everything else stays the same.
