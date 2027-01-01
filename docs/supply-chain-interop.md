# Supply-chain interop — SLSA v1.1 / in-toto, Sigstore bundles, SPDX 3.0, CSAF 2.0 and the policy summary

A buyer's procurement stack speaks standard formats: SLSA provenance that
`slsa-verifier`-style tools can read, Sigstore bundles that `cosign`
produced, CycloneDX 1.6 **or** SPDX 3.0 SBOMs, CSAF 2.0 advisories, and a
verdict a policy engine can gate on without shelling out. This page is how
tebako emits and verifies each of them — offline, in-process, in pure
Rust.

The normative text is [spec 53](spec/53-supply-chain-interop.md). The
format shapes are pinned by the schema cards
[`cyclonedx-1.6.schema.json`](spec/schemas/cyclonedx-1.6.schema.json),
[`spdx-3.0.schema.json`](spec/schemas/spdx-3.0.schema.json) and the
compliance-bundle card MINOR 4 (`csaf` evidence role).

## 1. in-toto Statement v1 + SLSA Provenance v1.1

Every `tebako publish` and every `tebako compliance bundle` carries a
provenance statement (`provenance.intoto.json`) rendered by one owner
(`tebako_verify::provenance`):

```json
{
  "_type": "https://in-toto.io/Statement/v1",
  "subject": [{"name": "app-1.0.0.tfs", "digest": {"sha256": "…"}}],
  "predicateType": "https://slsa.dev/provenance/v1.1",
  "predicate": {
    "buildDefinition": {
      "buildType": "https://tebako.org/attestations/publish/v1",
      "externalParameters": {"name": "app", "version": "1.0.0", "release": "tfs:github:acme/app:1.0.0"},
      "resolvedDependencies": [{"name": "acme/app@0123abcd"}]
    },
    "runDetails": {
      "builder": {"id": "https://tebako.org/builder/tebako-publish/v1", "version": {"tebako": "2.8.113"}},
      "metadata": {"invocationId": "tebako-…", "startedOn": "2027-01-01T00:00:00Z", "finishedOn": "2027-01-01T00:00:00Z"}
    }
  }
}
```

The statement is deterministic (fixed key order, content-derived
`invocationId`, the reproducible stamp when `SOURCE_DATE_EPOCH` is
pinned) — the signed bytes are the rendered bytes. Statements emitted
before spec 53 (predicate `https://slsa.dev/provenance/v1`) still verify.

Verify one offline, and bind the released artifacts to it:

```console
$ tebako-verify provenance provenance.intoto.json --artifact app-1.0.0.tfs --json
tebako-verify provenance: OK — in-toto Statement v1, https://slsa.dev/provenance/v1.1, buildType https://tebako.org/attestations/publish/v1, builder https://tebako.org/builder/tebako-publish/v1, 1 subject(s), 1 resolved dependencies, 1 artifact(s) bound: app-1.0.0.tfs -> app-1.0.0.tfs
```

Exit codes: 0 verified, 65 malformed statement (shape, `_type`,
`predicateType`, digest form, missing SLSA required fields), 70 a
same-named artifact whose bytes differ, 83 an artifact the statement does
not cover.

## 2. Sigstore bundle verification

`tebako-verify sigstore-bundle` verifies a Sigstore bundle
(`application/vnd.dev.sigstore.bundle+json;version=0.1|0.2|0.3`)
offline:

```console
$ tebako-verify sigstore-bundle bundle.json \
    --artifact app-1.0.0.tfs \
    --log-key rekor.pub --fulcio-root fulcio-root.pem \
    --require-anchored --json
```

What is verified:

- the DSSE signature over the DSSE v1 pre-authentication encoding (or the
  `messageSignature` over the artifact bytes) with the bundle's own key —
  ECDSA P-256/P-384 and Ed25519; RSA is a named refusal (65);
- the RFC 6962 Merkle inclusion proof: leaf `SHA-256(0x00 || canonicalizedBody)`
  reconstructs `rootHash` at `logIndex`/`treeSize`;
- the tlog body binds the content (the DSSE payload digest, or the
  artifact digest for `hashedrekord`);
- the signed checkpoint (`c2sp.org/signed-note`) names the same tree size
  and root;
- the certificate's validity window against the tlog `integratedTime`,
  its chain, and — with `--fulcio-root` — its link to the pinned root;
- the artifact: DSSE in-toto payload subjects, or `messageDigest`.

Anchoring is never assumed. Pin the transparency log's key with
`--log-key` (`logId.keyId` must equal the sha256 of the pinned key's
SPKI) and the CA root with `--fulcio-root`; with both verified the report
says `anchored: true`. Without them the bundle is integrity-verified and
reported **UNANCHORED** — `--require-anchored` refuses that (exit 72).
Exit codes: 0 verified, 65 malformed, 70 digest mismatch, 71 signature /
certificate invalid or expired, 72 anchor failure or unanchored when
required, 83 artifact not covered.

tebako does not emit Sigstore bundles: a Fulcio certificate and a Rekor
inclusion promise are issued by online services, and tebako's publish and
compliance lanes are offline. tebako's own attestation is the
OpenPGP-signed in-toto/SLSA statement plus its `.asc` / `.pqc.asc` arms; a
bundle produced by another tool in the same release is verified here.

## 3. SBOMs: CycloneDX 1.6 and SPDX 3.0

`tebako sbom` emits CycloneDX 1.6 by default; `--format spdx` emits the
SPDX 3.0.1 JSON-LD document for the **same inventory**:

```console
$ tebako sbom app-1.0.0.tfs --closure closure.txt --format spdx --out sbom.spdx.json
```

- CycloneDX 1.6: `bomFormat` `CycloneDX`, `specVersion` `1.6`, a
  content-derived `serialNumber`, the metadata subject, components with
  purl / SHA-256 hashes / license expressions / properties /
  external references, the dependency graph and annotations
  (`cyclonedx-1.6.schema.json`).
- SPDX 3.0.1 JSON-LD: `@context https://spdx.org/rdf/3.0.1/spdx-context.jsonld`,
  one `software_Sbom` over the root package and element set,
  `software_Package` elements with `software_packageUrl` (purl) and
  `verifiedUsing` hashes, `simplelicensing_LicenseExpression` elements,
  `Relationship` (`dependsOn`) elements and `CreationInfo`
  (`spdx-3.0.schema.json`).

Both are deterministic (`SOURCE_DATE_EPOCH` pinned when set), and the
twin test asserts every CycloneDX component's purl, version and hash
appears as an SPDX package with the same values. `--crypto` (the CBOM)
stays CycloneDX-only.

Validating the emitted document against the upstream CycloneDX / SPDX
schemas is an external step (`cyclonedx-cli`, `spdx-tools`); the schema
cards in this repo are the shape gates the tests validate against.

## 4. CSAF 2.0 advisories beside OpenVEX

The advisory ledger renders to a CSAF 2.0 VEX profile document
(`document.category: csaf_vex`) beside the OpenVEX 0.2.0 document:

```console
$ tebako-advisory csaf --ledger advisory-ledger.yaml --sbom sbom.cdx.json --out csaf.json
csaf: 2 product(s), 2 vulnerability record(s), category csaf_vex (CSAF 2.0), tracking tebako-vex-20261231
```

`tebako compliance bundle` carries it as `csaf.json` beside `vex.json`
(evidence role `csaf`, compliance-bundle card MINOR 4), and
`compliance verify` checks it through the CSAF structural gate and
requires every product it names to be an SBOM component.

The status mapping mirrors the OpenVEX one: `open` / `quarantined` /
`yanked` → `known_affected` with remediations and impact threats;
`fixed-in-pin` → `fixed`; `not-applicable` → `known_not_affected` with a
`flags[]` entry carrying the same justification label the OpenVEX
document uses; `under-investigation` → `under_investigation`. The Article
14 incident CSAF document (`article-14/csaf.json`) is unchanged.

## 5. The policy summary

`tebako-verify policy` runs the compliance bundle verification and
evaluates the declared requirements into one document a policy engine can
gate on:

```console
$ tebako-verify policy tebako-compliance-1.0.0 --require-signed \
    --require-provenance supplied --require-cbom --require-no-affected \
    --anchors signer.pub --out policy-summary.json --json
```

```json
{
  "policy_summary_schema": 1,
  "policy": {"id": "tebako-compliance", "requirements": ["require_signed", "require_provenance:supplied", "require_cbom", "require_no_affected"]},
  "bundle": {"verified": true, "exit_code": 0, "manifest_sha256": "…", "generated_at": "…", "subjects": […]},
  "observations": {"signed": true, "signatures_verified": 12, "provenance_source": "supplied", "sbom_components": 26, "vex": {"statements": 3, "affected": 0, "not_affected": 3, "under_investigation": 0}, "cbom": true, "csaf": true, "reproducibility": false, "cra_pack": false},
  "checks": [{"id": "bundle_integrity", "required": true, "status": "pass", "detail": "…"}, …],
  "decision": "allow",
  "deny_reasons": [],
  "exit_code": 0
}
```

`bundle_integrity` is always checked first and always required: a bundle
that fails verification is a `deny` (exit 83) whatever the requirement
list says. Each declared requirement adds one named check; `decision` is
`allow` iff all checks pass. The document is written for both decisions
(`--out`), so a gate can archive the reason it refused.
