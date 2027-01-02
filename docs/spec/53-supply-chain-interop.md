# 53 — Supply-chain interop: SLSA v1.1 / in-toto, Sigstore bundles, SPDX 3.0, CSAF 2.0 and the policy summary

**Status: SHIPPED** (the statement grammar: `crates/tebako-verify/src/provenance.rs`;
the bundle verifier: `crates/tebako-verify/src/sigstore.rs`; the policy
summary: `crates/tebako-verify/src/policy.rs`; the SPDX emitter:
`crates/tebako-sbom/src/spdx.rs`; the CSAF export:
`crates/tebako-advisory/src/csaf.rs`; the OpenVEX derivation:
`crates/tebako-advisory/src/openvex.rs`; the feed watcher:
`crates/tebako-advisory/src/watch.rs`; the SBOM reader + diff:
`crates/tebako-sbom/src/diff.rs`). Schemas
`docs/spec/schemas/cyclonedx-1.6.schema.json`,
`docs/spec/schemas/spdx-3.0.schema.json` and the additive
compliance-bundle schema card MINOR 4 (`docs/spec/schemas/compliance-bundle.yaml`,
evidence role `csaf`).

## The property

tebako ships its own signed arms, verdicts and OpenVEX, and a buyer's
policy engine speaks standard formats: SLSA provenance verified by
`slsa-verifier`-style tooling, Sigstore keyless bundles consumed by
`cosign`, CycloneDX 1.6 **or** SPDX 3.0 SBOMs, CSAF 2.0 advisories, and a
machine-readable verdict a gate can read without shelling out.

This spec fixes the interop surface at the format boundary. Everything
stays offline and in-process (spec 00 invariant 1): no
`slsa-verifier`, `cosign`, `csaf-validator` or `spdx-tools` is executed;
the tebako binary reads and writes the formats itself, and the JSON
Schema cards are the structural gates the tests validate the emitted
documents against.

## 1. in-toto Statement v1 + SLSA Provenance v1.1 (`tebako-verify provenance`)

### 1.1 The emitted statement

One owner of the statement grammar: `crates/tebako-verify/src/provenance.rs`.
`tebako publish` (`provenance.intoto.json`, spec 13 §5a / publish
attestation), the compliance bundle's synthesized provenance (spec 45 §3)
and the standalone verifier all read it.

```json
{
  "_type": "https://in-toto.io/Statement/v1",
  "subject": [{"name": "<asset>", "digest": {"sha256": "<64 lowercase hex>"}}],
  "predicateType": "https://slsa.dev/provenance/v1.1",
  "predicate": {
    "buildDefinition": {
      "buildType": "https://tebako.org/attestations/publish/v1",
      "externalParameters": {
        "name": "…", "version": "…", "release": "…",
        "registry": "…|null", "registry_sha256": "<hex>",
        "source": "…", "recipe": "…"
      },
      "resolvedDependencies": [
        {"name": "<source pin>"},
        {"name": "<recipe pin>"},
        {"name": "<registry file>", "digest": {"sha256": "<hex>"}}
      ]
    },
    "runDetails": {
      "builder": {"id": "https://tebako.org/builder/tebako-publish/v1",
                  "version": {"tebako": "<cli version>"}},
      "metadata": {"invocationId": "tebako-<32 hex>",
                   "startedOn": "<rfc3339>", "finishedOn": "<rfc3339>"}
    }
  }
}
```

- `_type` is the in-toto Statement v1 spelling; `subject[]` entries are
  in-toto ResourceDescriptors carrying a `digest` map (the released
  artifacts' sha256).
- `predicateType` is `https://slsa.dev/provenance/v1.1`. The legacy
  `https://slsa.dev/provenance/v1` line is accepted on input (a released
  statement is never invalidated by a later emitter) and never emitted.
- `buildDefinition` carries `buildType`, `externalParameters` (an object
  — required by SLSA v1.1) and `resolvedDependencies` (the pins the
  build resolved, as ResourceDescriptors; the registry row keeps its
  digest).
- `runDetails.builder.id` is a URI
  (`https://tebako.org/builder/tebako-publish/v1`) and the emitting
  toolchain version rides `runDetails.builder.version` (SLSA's
  version map). `runDetails.metadata.invocationId` is deterministic
  (derived from name, version and release — re-emitting the same
  statement is byte-identical); `startedOn`/`finishedOn` are the one
  reproducible stamp the publish/compliance lane pins
  (`SOURCE_DATE_EPOCH` when set) and are omitted when no stamp was
  given.
- Key order is fixed (tebako-json insertion order): the rendered bytes
  are the signed bytes.

### 1.2 The verifier

```
tebako-verify provenance <statement.json> [--artifact <file>]... [--json]
```

Strict, fail closed, offline:

| check | failure |
|---|---|
| `_type` is `https://in-toto.io/Statement/v1` | 65 |
| `predicateType` is SLSA provenance v1.1 (or legacy v1) | 65 |
| `subject[]` non-empty; each subject has a `name` and a `digest` map | 65 |
| every digest algorithm is one the verifier can check (`sha256`, `sha384`, `sha512`, `sha3-256`, `sha3-384`, `sha3-512`) and its value has the algorithm's hex length, lowercase | 65 |
| `buildDefinition.buildType` (a URI) and `externalParameters` (an object) present; `internalParameters` / `resolvedDependencies` well-typed when present | 65 |
| `runDetails.builder.id` present when `runDetails` is present; `metadata.startedOn`/`finishedOn` RFC 3339 when present | 65 |
| each `--artifact` whose file name matches a subject name has the recorded sha256 | 70 |
| each `--artifact` matches some subject digest | 83 |

The `--json` result (`verify_schema: 1` document) carries
`statement_type`, `predicate_type`, `build_type`, `builder_id`,
`builder_version`, `subjects[]`, `resolved_dependencies`,
`invocation_id`, `finished_on` and `artifacts[]`.

## 2. Sigstore bundle interop (`tebako-verify sigstore-bundle`)

### 2.1 The verifier

```
tebako-verify sigstore-bundle <bundle.json> [--artifact <file>]...
                 [--log-key <file>]... [--fulcio-root <file>]
                 [--require-anchored] [--json]
```

A Sigstore bundle (`mediaType: application/vnd.dev.sigstore.bundle+json;version=0.1|0.2|0.3`)
is verified offline, in pure Rust (base64 + `ring` + `sha2`; no new
native dependency):

1. **Structure** — the media type and version, exactly one content type
   (`dsseEnvelope` or `messageSignature`), the verification material
   (`certificate`, `x509CertificateChain` or `publicKey`), the tlog
   entries.
2. **Signature** — the DSSE signature over the DSSE v1
   pre-authentication encoding (`DSSEv1 LEN(type) type LEN(body) body`)
   or the `messageSignature` over the artifact bytes, verified with the
   bundle's own embedded key. Supported key types: ECDSA P-256, ECDSA
   P-384, Ed25519. RSA is a named refusal (65) — this verifier carries
   no RSA code path.
3. **Transparency log** — for the tlog entry:
   - the body binding: the entry's `spec.payloadHash` (kind `dsse` /
     `intoto`) or `spec.data.hash` (kind `hashedrekord`) is sha256 and
     equals the digest of the DSSE payload (or the artifact bytes); any
     other entry kind is a named refusal (65);
   - the RFC 6962 Merkle inclusion proof: the leaf hash is
     `SHA-256(0x00 || canonicalizedBody)`, the proof's sibling hashes
     reconstruct `rootHash` at `logIndex`/`treeSize` (a mismatch is 70,
     a malformed proof 83);
   - the signed checkpoint (`c2sp.org/signed-note` envelope): its note
     names the same `treeSize` and `rootHash`; its signature is verified
     when a log key is pinned;
   - the inclusion promise (`signedEntryTimestamp`): verified under the
     pinned log key when one is given.
4. **Certificate** — the validity window against the tlog
   `integratedTime` (the clock when no tlog entry exists), the chain
   signatures (each certificate signed by the next; ECDSA / Ed25519),
   and — when `--fulcio-root` is pinned — the chain's last link against
   that root. An expired certificate is 71.
5. **Artifact binding** — a DSSE payload of type
   `application/vnd.in-toto+json` is validated through the one statement
   grammar (§2) and its subject digests are matched against every
   `--artifact` (a same-named subject with a different digest is 70, an
   uncovered artifact 83); a `messageSignature` bundle requires
   `--artifact` (64) and its `messageDigest` must equal the artifact's
   SHA-256 (70).

### 2.2 Anchoring (what is and is not claimed)

No anchor is ever assumed. `--log-key` pins the transparency log's
public key (PEM `PUBLIC KEY` or DER SPKI; the log id `logId.keyId` must
equal the sha256 of the pinned key's SPKI DER, else 72) and
`--fulcio-root` pins the certificate authority root (PEM `CERTIFICATE`
or DER; a chain that does not link to it is 72). With both pinned and
verified, the report is `anchored: true`. Without them the bundle is
**integrity-verified and reported `unanchored`** (the summary line says
so); `--require-anchored` refuses an unanchored bundle (72).

The `--json` result carries `media_type`, `signature_kind`,
`payload_type`, `key_source`, `signature_verified`, `certificate`
(`chain_len`, `spki_alg`, `not_before`, `not_after`, `chain`,
`fulcio_root`), `tlog` (`entries`, `kind`, `log_index`, `tree_size`,
`root_hash`, `inclusion_proof`, `checkpoint`, `integrated_time`, `set`,
`log_id`, `log_key`), `artifacts[]`, `subjects[]` and `anchored`.

### 2.3 Emission position

tebako does not emit Sigstore bundles. A bundle's identity material is a
Fulcio-issued short-lived certificate (OIDC → Fulcio) and a Rekor
inclusion promise + inclusion proof; both are issued by online services,
and tebako's publish and compliance lanes are offline by construction
(spec 38 §3, spec 49). tebako's own release attestation remains the
OpenPGP-signed in-toto/SLSA statement (§2) + the `.asc` / `.pqc.asc`
arms; a Sigstore bundle published by any other producer in the same
release lane is verified by §3.1 offline.

## 3. SBOM interop (`tebako sbom --format spdx`) and CycloneDX 1.6 conformance

`tebako_sbom::Document` is the one inventory; two emitters read it:

- **CycloneDX 1.6** — `Document::emit` (the default; unchanged), pinned
  by `docs/spec/schemas/cyclonedx-1.6.schema.json`: `bomFormat`
  `CycloneDX`, `specVersion` `1.6`, a content-derived `serialNumber`
  (`urn:uuid:` v5 shape), `version` 1, `metadata`
  (`timestamp`/`tools`/`component`/`properties`), `components[]`
  (`type`, `bom-ref`, `name`, `version`, `purl`, `hashes` (`SHA-256`),
  `licenses[]` expressions, `properties`, `externalReferences`),
  `dependencies[]` (`ref`/`dependsOn`) and `annotations[]`.
- **SPDX 3.0.1 JSON-LD** — `Document::emit_spdx`:
  `@context: https://spdx.org/rdf/3.0.1/spdx-context.jsonld` and a
  `@graph` of `CreationInfo`, one `software_Sbom` (`rootElement` = the
  subject package, `element` = every package + license element),
  `software_Package` elements (`spdxId`, `name`, `packageVersion`,
  `software_packageUrl` = purl, `primaryPurpose`, `verifiedUsing`
  (`Hash`/`sha256`/hex), `hasDeclaredLicense` + `hasConcludedLicense`),
  `simplelicensing_LicenseExpression` elements and `Relationship`
  (`dependsOn`) elements. `spdxId`s are deterministic URIs
  (`urn:tebako:spdx:<kind>:<16 hex of the element identity>`).
  Pinned by `docs/spec/schemas/spdx-3.0.schema.json`.

```
tebako sbom <image.tfs | name[@version]> [--closure <path>] … [--format cyclonedx|spdx] [--out <path>]
tebako sbom --runtime <env-image.tfs> … [--format cyclonedx|spdx] [--out <path>]
tebako sbom --runtime-exe <exe> --crates <crate-inventory.json> --version <ver> … [--format cyclonedx|spdx] [--out <path>]
tebako sbom --stack [<asset.cdx.json>]… [--crate-inventory <crate-inventory.json>]… [--triplet <triplet>] --version <ver> … [--format cyclonedx|spdx] [--out <path>]
```

`--format` defaults to `cyclonedx`; `--format spdx` emits the SPDX 3.0
document for the same subject and inventory (the `--crypto` CBOM mode is
CycloneDX-only and refuses `--format spdx`). Both emitters follow the
determinism law (spec 15 §8): components sort by purl then digest, the
serial/`spdxId` derives from content, the timestamp reads
`SOURCE_DATE_EPOCH` when pinned (the wall clock otherwise), and two runs
on unchanged inputs are byte-identical. The stack mode (`tebako sbom
--stack`, spec 15 §8c.6) renders the same twin for the tebako stack
aggregate: its subject is tebako version × triplet and its components
merge the release's per-asset SBOMs through the composite grammar
(`tebako_sbom::compose::compose_stack`).

The twin test (`crates/tebako-sbom/tests/spdx_schema.rs`) asserts both
documents describe the same inventory: every CycloneDX component's purl,
version and SHA-256 appears as an SPDX `software_Package` with the same
`software_packageUrl`, `packageVersion` and `verifiedUsing` hash.

**The composite SBOM (spec 15 §8c, tebako#1475)** is a `Document` like
any other — `tebako_sbom::compose::compose` returns the same type and
`emit_spdx` renders it through the same emitter: the pressed payload is
the root `software_Package`, every merged group root (payload image,
runtime exe, runtime env image, bootstrap, link-unit) and every merged
component is a `software_Package` with its purl and hash, and the
subject→group-root and group-root→components edges render as
`Relationship` (`dependsOn`) elements. `tebako sbom <image> --format
spdx` reads the embedded composite (`tebako_sbom::compose::parse_cyclonedx`
→ `ParsedBom::into_document`) and emits the SPDX 3.0.1 twin — the
CycloneDX document on disk is never mutated by the rendering.
`tebako sbom <image> --layer <layer> --format spdx` renders the SPDX twin
of the filtered layer view (spec 15 §8c.4). The artifact-bound sidecar
composite (spec 15 §8c.2) and the embedded composite describe the same
component set; `tebako-verify sbom --sidecar` checks that.
### 3.1 SBOM diff between two releases (`tebako sbom diff`)

```
tebako sbom diff <a.cdx.json> <b.cdx.json> [--json] [--out <file>]
```

Two emitted CycloneDX 1.6 SBOMs are read back through the emitter's own
grammar (`tebako_sbom::diff::read_cyclonedx` — `bomFormat` `CycloneDX`,
`specVersion` `1.6`, `metadata.component` + `components[]`, each with
`name`, `version`, `purl` and the optional SHA-256 `hashes[]` entry) and
diffed keyed by purl — the component identity:

- **added** — a purl present only in `<b>`;
- **removed** — a purl present only in `<a>`;
- **changed** — a purl present in both whose SHA-256 differs (including
  a digest present in one document and absent in the other); both the
  `before` and `after` digests are named.

Every list sorts by purl (deterministic; a pure function of the two
documents). The `--json` document is `sbom_diff_schema: 1`:

```json
{"sbom_diff_schema": 1,
 "added":   [{"name", "version", "purl", "sha256"}],
 "removed": [{"name", "version", "purl", "sha256"}],
 "changed": [{"name", "version", "purl", "before", "after"}]}
```

The human rendering prints one `added` / `removed` / `changed` line per
component with its digest(s), then the `N added, M removed, K changed`
tally; identical inventories print `no differences`. **Differences are
data**: the command exits 0 with or without differences (the
`tebako bundle diff` convention, spec 50 §5); only a malformed document
(65) or a usage slip (64) fails. A document that is not a CycloneDX 1.6
SBOM is a named refusal (`specVersion` / `bomFormat` /
`metadata.component` named in the message).

## 4. CSAF 2.0 advisory export (`tebako-advisory csaf`, `csaf.json`)

The advisory ledger (spec 45 §4, schema `docs/spec/schemas/cve-ledger.yaml`)
is rendered as a **CSAF 2.0 VEX profile document**
(`document.category: csaf_vex`, `csaf_version: 2.0`) beside the OpenVEX
0.2.0 document — one ledger, one status mapping, two standard
serializations. One owner: `crates/tebako-advisory/src/csaf.rs`.

```
tebako-advisory csaf --ledger <ledger.yaml> --sbom <sbom.cdx.json>
                     [--out <file>] [--as-of <rfc3339>] [--title <title>]
                     [--publisher <name>] [--namespace <iri>]
```

- The product tree is the inventory's products (the SBOM's
  `metadata.component` plus every `components[]` entry; product id =
  the purl, with `product_identification_helper.purl`).
- One vulnerability record per advisory id (grouped across the ledger's
  `(component, pin)` entries): `cve` for a CVE id, `ids[]`
  (`system_name` `CVE` / `GHSA` / `OSV` / `tebako`) otherwise and for
  every alias, `title`, a `description` note, `references` when the
  ledger entry carries them.
- The status mapping is the OpenVEX mapping's mirror (spec 45 §5):

  | ledger status | CSAF `product_status` | extra |
  |---|---|---|
  | `open`, `quarantined`, `yanked` | `known_affected` | `remediations` (`vendor_fix`), `threats` (`impact`, severity + status) |
  | `fixed-in-pin` | `fixed` | `remediations` (`vendor_fix`, the fixed-in version) |
  | `not-applicable` | `known_not_affected` | `flags[]` with the OpenVEX justification label (`tebako_advisory::derive_justification`, spec 45 §5.1) and the evidence text |
  | `under-investigation` | `under_investigation` | `threats` (`impact`, the triage note) |

- An entry whose `(component, pin)` is not an inventory product is a
  named error (65) — the CSAF document never names a product the
  inventory does not describe.
- Deterministic: a pure function of the ledger, the inventory and the
  as-of stamp; the document id is `<publisher-slug>-vex-<YYYYMMDD>`.
- The structural gate (`tebako_advisory::validate_csaf`) checks the
  document category, `csaf_version` 2.0, title, publisher (with an
  absolute-URI namespace), tracking (status vocabulary, revision history,
  version = most recent revision number), TLP label, a non-empty product
  tree, and that every `product_status` / `flags` product id exists in
  the product tree.

**The compliance bundle carries it**: `tebako compliance bundle` emits
`csaf.json` beside `vex.json` (compliance-bundle schema card MINOR 4:
evidence role `csaf`, at most one, covered by the signature arms like
every other evidence file). `compliance verify` validates the document
through `validate_csaf` and requires every product it names to be an
SBOM component (the VEX coverage law, spec 45 §5).

The Article 14 incident CSAF document (`article-14/csaf.json`, spec 45
§13, `csaf_security_advisory`) is unchanged and remains its own lane: the
reporting clock is not the ledger.

### 4.1 One-command emission (`tebako-advisory export`)

```
tebako-advisory export --ledger <ledger.yaml> --sbom <sbom.cdx.json> --out <dir>
                       [--as-of <rfc3339>] [--title <title>]
                       [--publisher <name>] [--namespace <iri>]
```

The automatic path emits **both** standard serializations of the ledger
over one inventory in one command: `<dir>/csaf.json` (the CSAF 2.0 VEX
profile document, through the structural gate `validate_csaf`) and
`<dir>/vex.json` (the OpenVEX 0.2.0 document). One ledger, one status
mapping (`tebako_advisory::openvex` owns the OpenVEX derivation —
`derive_vex_statements` + `vex_document` — and the compliance bundle, the
`tebako advisory` snapshot and this verb all render through it; the CSAF
document reads the same mapping). The inventory is the SBOM's
`metadata.component` plus every `components[]` entry (the same
`products_from_cyclonedx` product set the CSAF product tree uses).
Deterministic: a pure function of the ledger, the SBOM and the as-of
stamp.

### 4.2 Feed ingestion and matching (`tebako-advisory watch`)

```
tebako-advisory watch --pins <pins.yaml> --ledger <ledger.yaml>
                      --feed <path|file://|http(s)://>...
                      [--offline] [--ledger-out <file>] [--write-ledger]
                      [--findings-out <file>] [--issues-out <file>]
                      [--advisories-out <file>] [--exploited-out <file>]
                      [--out <file>] [--format text|json|yaml]
                      [--issue-label <label>]
```

The watcher ingests the declared dependency closure (`--pins`, spec 04's
vendored-crypto pins document) and the feed documents, in one of five
shapes — the four affected-range feeds and the known-exploited
catalogue:

| feed shape | discriminator | what it contributes |
|---|---|---|
| OSV (JSON) | `vulns[]` / `id` + `affected[]` | affected version ranges, fixed versions, severity |
| GHSA (REST list) | `ghsa_id` / `advisories[]` | `vulnerable_version_range`, `first_patched_version` |
| NVD CVE API 2.0 | `vulnerabilities[].cve` | CPE → pin alias, range bounds, CVSS severity |
| **CSAF 2.0** | `document.csaf_version` (2.0 only) | `product_status.known_affected` product ids (purls → exact affected version), `fixed` product ids (fixed versions), `scores.cvss_v3`, `notes`, `references`, `cve` + `ids[]` |
| **CISA KEV** | `vulnerabilities[].cveID` | a known-exploited signal keyed by CVE id — **never** an affected-range source |

Feed matching is the monitor's one matcher (`parse_feed_document` +
`merge_advisories` + `evaluate`, spec 04 §2): advisories name a package
(OSV/GHSA/NVD names and CPE products map through the pin aliases; CSAF
purls resolve their package name and exact version), the pin's version is
evaluated against the affected intervals, and the result is appended to
the seen-CVE ledger (`update_ledger`, preserving seen entries the feeds
no longer carry) with the deterministic issue plan (`issue_actions`).

- **CSAF semantics.** Only `known_affected` product ids create affected
  ranges. `known_not_affected` and `under_investigation` are another
  producer's determinations and never mark a pin unaffected on this pin's
  behalf (fail closed); `fixed` product ids supply the component's fixed
  versions. A CSAF document that is not `csaf_version: 2.0`, a
  vulnerability that carries no `product_status` or no `cve`/`ids[]`,
  and a product id that is not a `pkg:` purl or has no `product_tree`
  purl are named refusals (65).
- **KEV semantics.** The CISA KEV catalogue carries no version ranges —
  it is an exploitation signal keyed by CVE id, never an affected-range
  feed. `watch` intersects the catalogue's CVE ids with the matched
  advisories' ids (id + aliases) and reports the **known-exploited
  matches** (`--exploited-out`, `tebako_kev_schema: 1`, each row naming
  the CVE id, component, pin, status and the catalogue's `dateAdded`).
  `parse_feed` (and therefore `scan`) refuses a KEV catalogue by name,
  steering to `watch`.
- **Acquisition.** `--feed` takes a local path, a `file://` URL, or (online)
  an `http(s)://` URL fetched in-process through `tebako-http` (ureq +
  rustls, the bundled roots; spec 00 invariant 1 — nothing is shelled
  out). `--offline` refuses every URL by name (65). The HTTP reader is the
  crate's one optional capability (`http`, default ON; the optional
  capability rule of spec 14): a build without it answers a URL feed with
  the named `FeatureDisabled` error (exit 69), never a silent fallback to
  the local files.
- **Refusals.** Every unsupported or malformed feed shape is a named
  refusal (65) that names the input and the shape it expected — the
  unrecognized envelope message lists the five accepted shapes.
- `scan` (the offline monitor) keeps its file-only surface and the same
  four affected-range shapes; `watch` is the online-capable verb.

## 5. The policy summary (`tebako-verify policy`)

```
tebako-verify policy <bundle-dir|archive> [--anchors <file|dir>]
                     [--require-signed] [--require-provenance supplied|synthesized|any]
                     [--require-cbom] [--require-csaf] [--require-sbom]
                     [--require-sbom-complete]
                     [--require-sbom-layer <payload|runtime|stack>]...
                     [--require-reproducibility] [--require-no-affected]
                     [--max-affected <n>] [--require-clean-vex]
                     [--require-vex] [--require-timeline-closed]
                     [--max-timeline-open <n>]
                     [--out <file>] [--json]
```

One document (`policy_summary_schema: 1`) a policy engine reads directly:

```json
{
  "policy_summary_schema": 1,
  "tool": "tebako-verify",
  "version": "<ver>",
  "target": "<path>",
  "policy": {"id": "tebako-compliance", "requirements": ["require_signed", "…"]},
  "bundle": {"verified": true, "exit_code": 0, "manifest_sha256": "<hex>",
             "generated_at": "<rfc3339>",
             "subjects": [{"role", "name", "version", "purl", "sha256"}]},
  "observations": {"signed": true, "signatures_verified": 12,
                   "provenance_source": "synthesized", "sbom_components": 26,
                   "evidence_files": 9, "advisories": 3,
                   "vex": {"statements": 3, "affected": 0, "not_affected": 3, "under_investigation": 0},
                   "cbom": true, "sbom": true,
                   "sbom_aggregate": "complete",
                   "sbom_layers": ["payload", "runtime", "stack"],
                   "csaf": true, "reproducibility": false, "cra_pack": false,
                   "timeline": null},
  "checks": [{"id": "bundle_integrity", "required": true, "status": "pass", "detail": "…"}],
  "decision": "allow",
  "deny_reasons": [],
  "exit_code": 0
}
```

- The bundle's own verification (`compliance::verify`, spec 45 §6) always
  runs first and is always a required check (`bundle_integrity`). A
  bundle that fails verification is a `deny`; no requirement list can
  turn it into an `allow`, and no requirement check is evaluated on an
  unverified bundle.
- Each declared requirement adds one named check: `require_signed`,
  `require_provenance` (`supplied` / `synthesized` / `any`),
  `require_cbom`, `require_csaf`, `require_sbom` (the bundle must carry a
  verified SBOM evidence file with a non-empty component inventory —
  spec 15 §8c), `require_sbom_complete` (the bundle SBOM's
  `compositions[].aggregate` must be `complete`), `require_sbom_layer:<layer>`
  (the bundle SBOM must carry components of that `tebako:sbom:layer`),
  `require_reproducibility`, `require_no_affected`
  (0 `affected` VEX statements), `max_affected` (≤ n), `require_clean_vex`
  (0 `affected` + 0 `under_investigation`),
  `require_vex` (the bundle's VEX carries at least one statement — a
  bundle whose `vex.json` states nothing carries no VEX determination at
  all), `require_timeline_closed` (the target is a CRA
  technical-documentation pack whose Article 14 timeline has every
  deadline row `met`; a target without a timeline is a deny — closed is
  required, absence is not closure) and `max_timeline_open` (≤ n open —
  `pending` / `late` / `missed` — Article 14 deadline rows; a target
  without a timeline has 0 open rows, use `require_timeline_closed` to
  demand a timeline exists). The timeline counts come from the pack's
  re-verified `article-14/timeline.yaml` (`CraPackSummary.timeline_open`
  / `timeline_deadlines`, spec 45 §13), never from a second read.
  `observations.timeline` is `{"incidents", "deadlines", "open"}` for a
  CRA pack and `null` otherwise. Every deny reason names the condition
  and the observed count (`require_timeline_closed: 3 of 3 Article 14
  deadline row(s) are not met`).
- `decision` is `allow` iff every check passed, `deny` otherwise.
  **Exit code: 0 allow, 83 deny** (the evidence class, spec 47 §7).
  `--out <file>` writes the document for both decisions; `--json` prints
  it as the `verify_schema: 1` result.
- The requirement names appear in `policy.requirements` in the fixed
  order the checks are evaluated.

## 6. Scope and limits

- **Schema validation is structural.** The schema cards are the
  emission's own shape declarations (the same pattern as
  `cbom.schema.json`, spec 15 §8b). Validating the SPDX document
  against the upstream SPDX 3.0.1 schema (or the CycloneDX 1.6 schema)
  requires the external `spdx-tools` / CycloneDX validators, which are
  not vendored and are not executed by any tebako lane; the cards pin the
  fields the emitters write and the tests validate every emitted
  document against them.
- **Sigstore anchoring is operator-pinned.** Without `--log-key` /
  `--fulcio-root` the verifier proves integrity and reports `unanchored`;
  it never claims an identity it did not anchor.
- **RSA** is not verified (named refusal, 65): the keys tebako's lanes
  meet are ECDSA P-256/P-384 and Ed25519.
- **SLSA levels are not adjudicated.** The verifier checks the statement
  against SLSA Provenance v1.1's required shape and binds subjects; the
  build's trust level (SLSA Build L2/L3) is the producer's claim in its
  build platform, not a property this statement can assert alone.
- **The watcher is a matcher, not a scanner of source.** It evaluates the
  declarations it is handed (the pins document, the SBOM inventory) — no
  source tree, no build graph, no binary is inspected. A feed that names
  no version range (CISA KEV) never invents one.
- **The fixture pipeline is a dry run.** `.github/workflows/compliance-pipeline.yml`
  runs over the checked-in fixtures under `fixtures/compliance-pipeline/`
  with a pinned `SOURCE_DATE_EPOCH` and `--offline`; live feed URLs are
  the operator's call (`tebako-advisory watch --feed <url>`).

## 7. Evidence and conformance

- `crates/tebako-verify/src/provenance.rs` unit tests: emission shape
  (v1.1 predicate, builder URI + version map, resolvedDependencies,
  deterministic invocationId, optional timestamp), legacy v1 acceptance,
  named refusals (wrong `_type`, wrong `predicateType`, malformed
  digest, unknown digest algorithm, missing SLSA required fields, empty
  subject set), and `verify_file` binding + mismatch (70) + uncovered
  artifact (83).
- `crates/tebako-verify/src/sigstore.rs` unit tests: DSSE PAE, the RFC
  6962 proof reconstruction for trees of size 1/2/3 + forged/short proofs,
  the media-type and version refusals; the CLI integration test
  (`crates/tebako-verify/tests/interop.rs`) builds a real ECDSA P-256
  certificate chain, DSSE envelope, tlog entry, inclusion proof,
  checkpoint and SET in-process and verifies the bundle end to end —
  anchored (pinned log key + root), unanchored, tampered payload (70),
  tampered signature (71), artifact mismatch (70), uncovered artifact
  (83), unpinned log id (72).
- `crates/tebako-verify/src/policy.rs` unit tests + `tests/interop.rs`:
  requirement ordering, an absent/malformed bundle denies with the
  verification's exit code, and a verified bundle allows/denies per the
  declared requirements (exit 0 / 83), with the `--json` document and
  `--out` file.
- `crates/tebako-sbom/tests/cyclonedx_schema.rs` and `spdx_schema.rs`:
  every emitted document validates against its card; determinism; the
  twin inventory agreement.
- `crates/tebako-advisory/src/csaf.rs` unit tests: status mapping, the
  not-affected flag label, an empty ledger, an entry outside the
  inventory (named error), a dangling product_status reference (refused).
- `crates/tebako-cli/tests/compliance.rs`: the bundle's `csaf.json`
  evidence, its signature arms, and verification.
- `crates/tebako-advisory/tests/watch.rs`: the CSAF 2.0 + CISA KEV
  fixture feeds matched against the pins (finding, KEV known-exploited
  row, ledger append, byte-identical reruns); the `--offline` refusal of
  a URL feed; every feed-shape refusal by name (CSAF 3.0, KEV row
  missing `dateAdded`, unknown envelope, KEV handed to `scan`);
  `tebako-advisory export` emitting `csaf.json` + `vex.json` from one
  ledger and one inventory, deterministically.
- `crates/tebako-sbom/src/diff.rs` unit tests: added / removed / changed
  with digests, the empty diff, the named malformed-document refusals.
- `crates/tebako-cli/tests/compliance_pipeline.rs`: the scheduled-run
  equivalent — `watch` over the CSAF + KEV fixture feeds produces the
  ledger and the known-exploited match, the compliance bundle carries
  `csaf.json` + `vex.json` for the new CVE, the CRA pack carries the
  Article 14 `timeline.yaml` + `csaf.json` + `vex.json`, the policy gate
  denies on `require_no_affected` (1 affected), `require_timeline_closed`
  (3 of 3 open) and `max_timeline_open` (2 < 3) and allows with
  `require_vex` + `max_timeline_open: 3`; a bundle without a timeline is
  denied by `require_timeline_closed`; `tebako sbom diff` names added /
  removed / changed with digests, prints `no differences`, and refuses a
  malformed document (65).
