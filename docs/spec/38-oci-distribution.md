# Spec 38 — OCI distribution (`tfs+oci:`)

Status: **SHIPPED** — the grammar, the artifact model, and the credential
amendments are implemented (`crates/tebako-oci/` +
`crates/tebako-resolve/src/oci.rs`); the resolver speaks `tfs+oci://`
(`crates/tebako-resolve/src/reference.rs`). Amended 2026-11-24
(tebako#1114): the §3 payload tag derivation carries the release tag's
serial on serial rebuilds. Amended 2026-12-28 (tebako#1355): the §3/§13
additive attachment mirror (SBOM/provenance/VEX) rides the OCI v1.1
Referrers API when verified/supported and sibling digest-tags
otherwise; signatures remain mandatory sibling digest-tags. Amended
2026-12-30 (tebako#1395): §14 adds the OCI image-layout air-gap
carrier — `tebako oci export|import|verify` (the layout, the signed
layout manifest sidecar, the named failure classes).

Normative specification of the **OCI distribution channel**: payload
images, runtime bundles, and registry indexes published to any OCI
Distribution Spec v1.1 registry (GHCR, Harbor, zot, ECR, ACR, GitLab CR)
as generic artifacts, resolved through one new reference class beside
spec 04 §1's family. The channel is an ADAPTER — the store layout
(spec 05 §3), the trust pipeline (spec 09), and the declarative
platform-selection law (spec 04 §2) are untouched.

## 1. Why (the ceiling, again — and the self-hosted tier)

- **The per-tag asset ceiling.** Spec 36 §1 measured the GitHub release
  ceiling (1,000 assets per release object; the ruby catalog is
  ~1,800 per-file assets and forces the line-shard choreography). An OCI
  registry has no per-release asset concept at all: every artifact is
  blobs + a manifest, addressed by tag or digest. The catalog publishes
  flat.
- **The fourth operator tier.** Spec 37 §9's three tiers (static HTTPS,
  the git host they run, airgap) miss the shop that already runs
  Harbor/ECR/ACR and wants "our own internal payload instance" off the
  shelf — with the registry's own RBAC, retention, and replication.
  OCI is that tier, and it needs no tebako-side service (spec 00
  invariant 9 stands: no default service, no server to run).
- **What this never adds:** a resolution priority, a default registry
  host compiled into any binary (docker.io is NOT privileged — a
  reference names it explicitly or not at all), a silent fallback
  between channels, a second signature mechanism.

## 2. The reference grammar (spec 04 §1 amendment)

One new PROTOCOL-class form. The host is ALWAYS explicit — there is no
canonical OCI SaaS — so the form is the `tfs+<svc>://host` shape of
spec 37 §4, never the bare `tfs:<svc>:` SaaS shape:

```
OCI adapter:
  tfs+oci://<registry>[:port]/<repo>[:<tag>|@<digest>][?sha256=<64 hex>]

  tfs+oci://ghcr.io/tebako-packages/metanorma:1.2.3-linux-gnu-x86_64
  tfs+oci://harbor.corp.internal/team/metanorma:1.2.3
  tfs+oci://ghcr.io/tamatebako/tebako-runtime-ruby@sha256:<64 hex>
  tfs+oci://127.0.0.1:5000/fixtures/tool:1.0          (loopback — §8)

DIGEST PINS (two distinct pins, never conflated):
  @sha256:<64 hex>   pins the MANIFEST digest (the OCI-native immutable form)
  ?sha256=<64 hex>   pins the ARTIFACT bytes (the layer blob — the same
                     anchor vocabulary every other reference class uses)
```

ABNF (normative; the OCI distribution-spec name/tag grammars are
incorporated, not re-invented):

```
oci-ref   = "tfs+oci://" host [ ":" port ] "/" repo
            [ "@" digest | ":" tag ] [ "?" "sha256=" 64HEXDIG ]
host      = <lowercase DNS name | IPv4 | "[" IPv6 "]" | "localhost">
repo      = component *( "/" component )
component = [a-z0-9] *( [a-z0-9] | ( "." | "_" | "__" | "-" ) [a-z0-9] )
tag       = [A-Za-z0-9] *( [A-Za-z0-9] | "." | "_" | "-" )   ; ≤ 128 chars
digest    = "sha256:" 64HEXDIG
```

- **MECE (locked):** the tag splits at the LAST `:` (a `host:port`
  never collides — the host came off at the first `/`, exactly the
  `tfs+github://` rule); `@` selects the digest form; a reference
  carrying both `:tag` and `@digest` is `Invalid`. Repo names are
  lowercase-only per the distribution grammar — an uppercase byte in
  `repo` is a parse-time `Invalid` (65), never a downcasing guess.
- **The bare form `tfs:oci:…`** is the named `Invalid` steering to the
  hosted spelling: "the OCI form is `tfs+oci://<registry>/<repo>` —
  there is no canonical OCI host; name the registry explicitly"
  (the `UnsupportedService` pattern of spec 37 §4: a refusal that
  teaches, never a guess). docker.io is reachable only as an explicit
  host (`tfs+oci://registry-1.docker.io/library/…`).
- **No `#artifact` concept.** The tag/digest IS the selector; there is
  no multi-asset listing to disambiguate (the `AmbiguousAssets` class
  never fires on this adapter). Repo layout (one repo per payload, one
  repo per factory line) is publisher policy; the grammar fixes only
  the tag derivation (§3).
- Both pins may ride one reference. Each is verified fail-closed at its
  moment: the manifest digest at manifest read (69/70 class below), the
  byte pin against the layer descriptor BEFORE the stream starts and
  again inline at end-of-stream (`Sha256Mismatch`, exit 70 — spec 04
  §3's discipline, unchanged).

Spec 04 §1's dispatch table gains one row:

| scheme | adapter |
|--------|---------|
| `tfs+oci:` | the OCI distribution adapter (this spec) |
| anything else | **named error listing the classes** (the list gains the OCI form) |

A pre-OCI tebako reading a registry whose `release.ref` is `tfs+oci:`
fails at parse with the named classes-listing error (65) — loud, never
a guess (the additive rule does not cover a PRIMARY ref in an unknown
class; that is exactly the spec 36 §4 compat-window behavior).

## 3. The artifact model (locked)

**One OCI artifact per served file.** Every artifact is an OCI image
manifest (distribution-spec v1.1 form) with `artifactType` set, the
empty config (`application/vnd.oci.empty.v1+json`, the canonical `{}`
bytes), and EXACTLY ONE layer — the file's raw bytes. No tar
wrapping, no compression: the layer blob IS the file, so the layer
digest IS the artifact's sha256 — the `.sha256` sidecar's exact
equivalence (spec 05 §2/§4's anchor transfers without a second pin
file). A manifest violating the shape (≠1 layer, a foreign
`artifactType`, a missing required annotation) is the named
`OciArtifactMalformed` (69), never a best-effort read.

| artifact class | `artifactType` | layer media type |
|---|---|---|
| payload image (`.tfs`) | `application/vnd.tebako.tfs.v1` | `application/vnd.tebako.tfs.v1+layer` |
| runtime bundle (spec 36) | `application/vnd.tebako.runtime-bundle.v1` | `application/vnd.tebako.runtime-bundle.v1+tar.gz` |
| registry index (`tpkg-registry.yaml`) | `application/vnd.tebako.registry.v1` | `application/vnd.tebako.registry.v1+yaml` |
| detached OpenPGP signature | `application/vnd.tebako.signature.v1` | `application/vnd.tebako.signature.v1+asc` |
| blksum sidecar (spec 39 §3) | `application/vnd.tebako.blksum.v1` | `application/vnd.tebako.blksum.v1+json` |
| additive SBOM attachment | `application/vnd.cyclonedx+json` | `application/vnd.cyclonedx+json` |
| additive provenance/attestation attachment | `application/vnd.in-toto+json` | `application/vnd.in-toto+json` |
| additive VEX/advisory attachment | `application/vnd.openvex+json` | `application/vnd.openvex+json` |

**Annotations mirror resolution fields only** (the spec 03 §4 tier-3
rule — the registry mirrors, never duplicates authority). The full L1
manifest stays in-image (tier 1, authoritative); annotations carry the
L3 subset, so a dispatcher never pulls a blob to resolve:

| annotation | content |
|---|---|
| `org.opencontainers.image.title` | the served file name (the shard's `filename` spelling for bundles — flowed, spec 05 §2's SSOT rule) |
| `org.tebako.name` / `org.tebako.version` / `org.tebako.kind` | the L1 IDENTITY mirror |
| `org.tebako.triplet` | the host triplet, or `universal` |
| `org.tebako.entrypoints` | comma-separated names (payloads) |
| `org.tebako.runtime-requirement` | the requirement object, JSON-encoded (payloads) |
| `org.tebako.runtime.shard` | the per-package shard JSON VERBATIM (runtime-bundle artifacts only — one manifest read replaces the shard fetch of spec 36 §4) |
| `org.tebako.signature.keyid` / `org.tebako.signature.subject` | the signer's PRIMARY keyid (spec 09 §9's primary rule) / the digest of the signed blob (signature artifacts only) |
| `org.tebako.blksum.subject` | the digest of the image blob the sidecar serves (blksum artifacts only — the sibling the tag is keyed by) |
| `org.tebako.sbom.subject` / `org.tebako.provenance.subject` / `org.tebako.vex.subject` | the digest of the subject payload/runtime MANIFEST the attachment mirrors (`sha256:<manifest digest>`) — additive attachment artifacts only; the L3 mirror fields above are copied from that subject manifest |

**Tag derivation (locked — the single owner of both rules is this
section):**

- payload: `<version>` for `universal`, `<version>-<triplet>` per
  triplet (tebako version/triplet characters are a subset of the OCI
  tag grammar by construction). **The serial rule (amendment,
  tebako#1114):** when the publish rides a serial-carrying release tag
  — `<version>-<serial>`, the serial one or more ASCII digits, the
  registry's serial-rebuild spelling (the row version stays bare, the
  git tag carries the serial, the row's `release.ref` moves to the
  newest serial) — the payload tag derives from the TAG:
  `<version>-<serial>` for universal, `<version>-<serial>-<triplet>`
  per triplet. A repair publish then never collides with the
  already-published bare-version tag, and the row's `oci:` mirror
  carries the serial-carrying tag (§7), so `channel: oci` consumers
  resolve the newest serial exactly as the moved `release.ref` resolves
  it on the git-host lane. Any other release-tag shape keeps the bare
  `<version>` base — byte-for-byte the pre-amendment rule; a tag that
  merely ends in digits but is not exactly `<version>-<serial>` (a
  `v`-prefixed or otherwise foreign tag) is NOT a serial and changes
  nothing. **The multi-line arm (amendment, the 1.19.1-2
  OciTagConflict):** a multi-line payload's flavor line carries the
  version `<base>-<flavor>` (e.g. `1.19.1-ruby3.3`) while the re-press
  rides the release's shared serial tag `<base>-<serial>` — the serial
  belongs to the release, shared across lines. The payload tag's base
  is then the line-aware `<version>-<serial>` (`1.19.1-ruby3.3-2`), so
  the flavor line's tags carry the serial exactly as the default
  line's do and a repair publish never collides. The match is precise:
  the tag is `<base>-<digits>` AND the version is `<base>-<nonempty
  flavor>`; a version equal to the base (no flavor) or a tag whose
  serial carries a further suffix never matches.
- runtime bundle: the bundle STEM verbatim
  (`tebako-runtime-<ver>-<lang>-<lv>-<triplet>` — spec 36 §2's spelling;
  the factory declares it, consumers flow it). The OCI lane opened with
  the post-tebako#716 grammar: pre-#716 (per-file-era) lines never
  publish to OCI, so a selector-less locator composes the new-era
  spelling only.
- registry index: `latest` by convention; publishers MAY add version
  tags; operators pin with the `@sha256:` form.
- signature: `sha256-<64 hex of the SIGNED BLOB's digest>.asc` — keyed
  by the signed bytes, derived deterministically from the layer
  descriptor the fetcher already holds. No listing, no guessing.
- blksum sidecar (added with spec 39 §8's OCI arm):
  `sha256-<64 hex of the IMAGE blob's digest>.blksum.json` — the same
  sibling digest-tag rule as the signature's, keyed by the image bytes.
  The artifact's layer digest IS the sidecar document's own sha256 —
  the seed descriptor's `blksum_sha256` pin (spec 39 §3) binds it with
  no second file.
- additive attachment mirrors (tebako#1355): `sha256-<64 hex of the
  SUBJECT MANIFEST's digest>.<suffix>` — keyed by the subject manifest
  digest, never a payload tag, with suffix `sbom.cdx.json`,
  `provenance.intoto.json`, or `vex.json` respectively. The same tag is
  used on the Referrers API path and the sibling fallback path, so
  discovery has one deterministic spelling either way.

**Per-triplet tags, never an OCI image index (locked — the tebako#695
DECIDE).** Platform selection in tebako is the REGISTRY's declarative
job (spec 04 §2, locked: "the adapter NEVER auto-picks by host
triplet"). An OCI index manifest would import a second, adapter-side
platform matcher — and its `os`/`arch` vocabulary cannot express tebako
triplets (`linux-gnu` vs `linux-musl` is a libc axis OCI has no word
for; spec 05 §5's wheel-tag table rides the triplet axis alone for the
same reason). One artifact per image under a per-triplet tag keeps the
declarative law absolute, keeps byte-identity with the GitHub-releases
artifact trivially auditable (same blob, same digest), and keeps the
payload case and the runtime-pair case on ONE shape. A future
multi-file need ships as a new artifact CLASS, never a second layer
meaning and never an index.

**Signatures ride sibling digest-tags, not the referrers API
(locked).** The v1.1 referrers API is the semantically rich form, but
the issue's target set (ECR, ACR, Harbor, zot) is exactly where
referrers coverage is uneven in 2026, and a referrers-required design
would re-introduce per-registry capability negotiation — a silent
capability matrix, the opposite of named errors. The sibling-tag form
is distribution-spec v1.0-clean, deterministic, and preserves spec 09
§5's every-served-name rule literally: the served name (the tag) has
its own `.asc` artifact, one signature covers exactly one artifact,
nothing is ever "covered by" a container's signature. For `tfs+oci`
release refs the registry row's `signature.asc` locator is DERIVED by
the tag rule — an authored `asc` field on such a row is a named
registry validation error (a locator that would be ignored is an
authoring bug), while `signature.keyid` pins identity exactly as today.

**Additive attachments ride the Referrers API when verified/supported
and sibling digest-tags otherwise (locked, tebako#1355).** SBOM
(CycloneDX 1.6 JSON, `application/vnd.cyclonedx+json`), provenance /
attestation (in-toto Statement v1 / SLSA Provenance v1 JSON,
`application/vnd.in-toto+json`), and the VEX/advisory summary (OpenVEX
0.2.0 JSON, `application/vnd.openvex+json`) are published as ADDITIVE
OCI artifact mirrors attached to the payload/runtime MANIFEST digest.
They are informational: the trust anchor remains spec 09's signed
sidecar / sibling digest-tag signature, and no verifier, resolver, or
`tfs+oci:` fetch path ever consults referrers or attachments for trust
or resolution. Tampering with, deleting, or omitting an attachment
never changes a trust classification; verification is byte-identical
whether or not attachments exist.

- **Capability probe (not a silent matrix).** On publish the adapter
  probes `GET /v2/<repo>/referrers/<subject-manifest-digest>` with
  `Accept: application/vnd.oci.image.index.v1+json`. A 200 answer (an
  image index, possibly empty) means the OCI v1.1 Referrers API is
  supported: the attachment manifest carries the v1.1 `subject`
  descriptor (`mediaType`, `digest`, `size`) and the registry indexes
  it. A 404/405 answer means unsupported: the attachment manifest
  omits `subject` and discovery uses the sibling digest-tag fallback.
  Every probe result is journaled in the publish notes (`attached via
  the OCI v1.1 Referrers API` vs `attached as a sibling digest-tag
  (registry Referrers API not supported)`). See §13 item 2 for the 2026
  conformance matrix and what was verified locally (zot) versus
  documented/assumed (GHCR, Harbor, ACR, ECR, GitLab CR).
- **Both paths push the deterministic sibling tag** (`§3`'s
  `sha256-<subject manifest hex>.<suffix>`): it is the write-once key,
  the idempotence key, and the fallback discovery form; no payload,
  signature, or blksum tag ever moves.
- **Write-once / idempotence (same safeguards as signature siblings).**
  A standing attachment manifest at the subject-keyed tag whose
  class-specific subject annotation names the same subject digest is
  the idempotent skip, journaled; a standing manifest that names a
  different subject is the named `OciTagConflict` (69). Attachments are
  never `--re-attest`-able (that flag stays signature-class only).
- **Annotations.** Each attachment manifest mirrors the subject
  manifest's L3 fields (`title` is the attachment's served file name;
  `org.tebako.name`/`version`/`kind`/`triplet` and the payload's
  `entrypoints`/`runtime-requirement` when present) and carries its
  subject digest (`org.tebako.sbom.subject` /
  `org.tebako.provenance.subject` / `org.tebako.vex.subject` =
  `sha256:<subject manifest digest>`). The in-image L1 manifest stays
  authoritative — no duplicated authority.
- **Content sources.** The SBOM is rendered by `crate::sbom` (the one
  CycloneDX owner, degraded image-gemspec inventory for the payload
  lane); the provenance attachment is the publish's
  `provenance.intoto.json` statement (`--no-provenance` omits it
  loudly); the VEX is rendered by `crate::compliance`'s OpenVEX
  derivation against an optional `--advisories <ledger.yaml>` ledger
  (absent: a valid empty OpenVEX document, `statements: []`).
- **Inspection/collection.** `tebako oci attachments <ref> [--out
  <dir>] [--json]` lists every attachment found through the Referrers
  API or the sibling tags, and optionally downloads the blobs; no
  ORAS shell-out. The spec 45 compliance bundle (`tebako compliance
  bundle`, tebako#1343) remains the offline evidence-bundle surface.
- **ORAS-compatible discovery (docs only; shipped tebako never
  shells out to ORAS).** Enterprise scanners can discover the same
  mirrors with standard tooling:

  ```
  oras discover ghcr.io/tebako-packages/metanorma@sha256:<manifest digest>
  oras pull ghcr.io/tebako-packages/metanorma@sha256:<attachment manifest digest>
  # fallback (no Referrers API):
  oras manifest fetch ghcr.io/tebako-packages/metanorma:sha256-<manifest hex>.sbom.cdx.json
  ```

## 4. The registry index over OCI (spec 04 §2 / spec 37 §4 amendment)

A `tpkg-registry.yaml` published as a §3 registry-class artifact is a
REGISTRY LOCATION — the third location form, beside the git-host forms
and spec 37 §4's `tfs+https://` registry file:

```
tebako add-registry tfs+oci://harbor.corp.internal/team/tpkg-registry[:tag]
tebako add-registry tfs+oci://harbor.corp.internal/team/tpkg-registry@sha256:…
```

- The alias derivation, the book model, `require_signed`, the official
  seed — all of spec 37 §2 applies unchanged (the alias derives from
  the ref's repo component).
- **TTL mapping (locked):** a TAG-pulled OCI registry rides the
  dispatch-time cache exactly like the git-host default-branch form —
  `registries/<sha>.yaml` + `.fetched-at`, 24 h TTL, spec 05 §4's
  stale-serve on refresh failure (the manifest digest is recorded in
  the cache sidecar; a refresh that resolves the same digest re-serves
  the cached bytes, saving the blob pull). A DIGEST-pulled OCI registry
  is the pinned-immutable form — the analog of
  `tfs:<svc>:owner/repo:version#tpkg-registry.yaml`: cached forever,
  never re-fetched, TTL inapplicable.
- `TEBAKO_OFFLINE=1`: cached-within-TTL serves; anything else is the
  named offline error. Unchanged semantics, new adapter.

## 5. The resolve/fetch path (spec 05 §2/§4/§6 amendment)

Manifest reads (and the shard/registry-YAML blobs they name) join the
"small buffered GETs" class; the artifact blob is a spec 05 §6
FetchPlan ITEM — the pipeline owns transport, integrity, scheduling:

1. **Manifest read.** GET `/v2/<repo>/manifests/<tag|digest>` with the
   §6 credential decision; a `?sha256=` byte pin is checked against the
   layer descriptor digest BEFORE the blob stream starts (a fail-fast
   70, never a wasted pull); an `@sha256:` reference verifies the
   returned manifest against the pin (the registry's
   `Docker-Content-Digest` and the body digest must agree — 70 class).
2. **Blob pull.** GET `/v2/<repo>/blobs/<digest>` streams through the
   pipeline's HashWriter — one pass, constant memory, the inline sha256
   compared against the layer digest AND any byte pin. The layer digest
   is the registry-supplied trust anchor; the store's `.sha256` marker
   is written from it, byte-identical in shape to today's sidecars.
3. **Commit.** The commit closure owns install semantics exactly as
   today: the store's per-entry flock (120 s, stale-lock hint), tmp +
   rename, the spec 05 §4 commit order (the manifest mirror is the
   commit point — a version whose mirror is absent was never
   installed), signature verification per spec 09 BEFORE the bytes
   enter the cache. A partial pull is invisible by the same proof.
4. **Runtime bundles.** A `kind: runtime` row whose `release.ref` is
   `tfs+oci:` resolves through spec 37 §8's chain: the locator
   derivation (`release_download_locator`) gains the OCI arm, and the
   fetch runs the bundle flow below. OCI runtime distribution is
   bundle-era only: per-file-era lines stay on their git-host releases
   forever (keep-forever, spec 13 §8) and never publish to OCI.
   - **The fetch tag.** A selector-less locator tags the bundle STEM
     (`tebako-runtime-<ver>-<lang>-<lv>-<triplet>` — §3's tag rule, the
     factory's spelling flowed verbatim; the OCI lane is post-tebako#716,
     so only the language-carrying spelling exists here); an authored
     `:tag` or `@sha256:` selector rides exactly as written (spec 37 §8's
     authored-selector law).
   - **One manifest read replaces the shard fetch.** The per-package
     shard comes from the bundle manifest's `org.tebako.runtime.shard`
     annotation (§3) and is gated THREE ways before any blob streams:
     the shard's identity triple (`<engine>_version` /
     `tebako_version` / `platform`) must match the runtime being
     resolved — a mismatch means the tag resolved another runtime's
     publish (69); the shard MUST declare a `bundle` block — a
     per-file-era shard over OCI is the named bundle-era-only refusal
     (69), never a per-file fallback; and the layer descriptor
     digest — which IS the bundle's `.sha256` sidecar (§3) — must
     agree with the shard's bundle pin (a disagreement is 70, nothing
     installed).
   - **The plan re-resolves by digest.** The FetchPlan item re-reads
     the ALREADY-RESOLVED manifest by its digest — the tag's
     mutability never reaches the stream — and streams the one bundle
     layer under the RuntimeBundle shape law; spec 36 §4 then runs
     VERBATIM (the signature verified FIRST — the `.asc` sibling
     digest-tag derived from the signed blob's digest, a
     declared-but-unfetchable signature refused 71 exactly like the
     git-host lane — then bundle digest → in-process unpack →
     per-member pins → the spec 05 §3 layout). The staged store entry
     is indistinguishable from a git-host bundle install, the origin
     markers excepted (point 5's digest-pinned form).
   - **The lazy mode degrades loud.** OCI serves the bundle whole —
     there is no per-file arm and no blksum probe on this channel —
     so the lazy mount mode against an OCI source is the loud eager
     fallback (`event=lazy-fallback reason=oci-bundle-era-only`) and
     the install completes eager.
   - **`channel: oci` covers runtime rows.** A book entry declaring
     `channel: oci` (§11) routes the picked runtime row through its
     per-triplet `oci:` mirror field — fail-closed exactly like the
     payload lane: a universal row, a host-covered row lacking the
     mirror, or an unparsable one is a named 65 error naming the
     registry and the row; never a fallback to the primary
     `release.ref`.
5. **The origin marker** records the concrete digest-pinned form
   (`tfs+oci://<host>/<repo>@sha256:<manifest digest>`) even for tag
   pulls — spec 37 §7's origin binding and `tebako cache list` work
   unchanged, channel included.

The retry/throttle law is tebako-http's, per worker per connection,
unchanged; the plan-cancel failure law is spec 05 §6's, unchanged
(first named error surfaces, every tmp dropped, nothing partial in the
store).

## 6. The credential chain (spec 37 §5 amendment)

The two-tier book is untouched in shape; the OCI adapter adds one
fallback tier and the distribution-spec token flow:

1. **Tier 1** — the directing registry's alias, confinement included
   (the tier-1 `allowed_hosts` set for an OCI registry is its registry
   host; derivation rides the same base-URL construction SSOT).
2. **Tier 2** — the URL's exact host.
3. **The docker/config.json fallback (NEW, OCI-class URLs only):**
   static `auths[<host>]` entries (the base64 `user:pass` pair) from
   `~/.docker/config.json` (plus `$DOCKER_CONFIG`), journaled as
   `token:docker-config:<host>`. `credHelpers`/`credsStore` entries
   covering a referenced host are the named
   `DockerCredentialHelperUnsupported` (65) — helpers are shell-outs,
   forbidden by the no-shell-outs law, and the steer says so (move the
   token into a `credentials:` entry's env var). An unparsesable docker
   config is `DockerConfigMalformed` (65), never a silent skip.
4. **Anonymous.**

- **The Bearer token flow (normative):** every registry call runs the
  distribution-spec challenge dance — on 401 with
  `WWW-Authenticate: Bearer realm=…,service=…,scope=…`, GET the realm
  with the basic credential (`user:password`; the `token_env` value
  MUST carry the pair — a value without `:` is `CredentialRequired`
  naming the expectation, never a username guess), then ride the
  returned bearer. Anonymous pulls challenge identically without
  credentials (GHCR's anonymous-token shape). Tokens cache per process
  keyed by (realm, service, scope, credential class); a 401 against a
  cached token re-challenges ONCE, then fails named. A malformed or
  Basic-only challenge is `OciTokenChallengeInvalid` (69).
- **Confinement (locked, spec 37 §5's rule extended):** the basic
  credential is presented to the challenge REALM via the ordinary book
  lookup on the realm URL's host — a realm whose host is not the
  registry host matches its own tier-2 entry or is the named
  `OciCrossHostAuthRefused` (69) steering the operator to add one (this
  covers docker.io's `auth.docker.io` with zero special cases and zero
  hardcoded hosts). The returned bearer rides ONLY to the registry
  host — never cross-host, never to a redirect target (ureq's
  `RedirectAuthHeaders::Never` stands).
- The header shape by service class gains the OCI row:
  `Authorization: Basic <base64(user:pass)>` to the realm,
  `Authorization: Bearer <token>` to the registry — the adapter owns
  the shape; authored config never spells header mechanics.
- Every fetch journals host + credential class, values redacted —
  spec 37 §5's audit trail, new classes (`token:docker-config:<host>`)
  included.

## 7. The publish path (spec 04 §2 / spec 16 §5 amendment)

The normative publisher is `tebako publish` — the OCI leg is in-process
(blob mount attempts first, monolithic POST+PUT upload, manifest PUT),
never the ORAS CLI (the no-shell-outs law binds shipped artifacts and
tests; ORAS in a CI workflow is permitted sugar, never the contract).

- `tebako publish … --oci tfs+oci://<host>/<repo>` uploads each
  payload's §3 artifact (plus signature artifacts when signing, plus
  the blksum sidecar sibling for every payload the staged sidecar
  exists for — spec 39 §8, plus the three additive attachment mirrors
  of §3 — SBOM, provenance, VEX — keyed by each payload's manifest
  digest; `--advisories <ledger.yaml>` feeds the VEX, `--no-provenance`
  omits the provenance statement and its attachment) from
  the SAME staged bytes the git-host release leg uploads, and writes
  the additive `oci:` mirror field into the registry row it maintains:

  ```yaml
  platforms:
    x86_64-linux-gnu:
      artifact: metanorma-1.2.3-linux-gnu-x86_64.tfs
      sha256: "…"
      oci: tfs+oci://ghcr.io/tebako-packages/metanorma:1.2.3-linux-gnu-x86_64
  ```

  The mirror locator derives from the same string the push derived
  (§3): a serial rebuild's publish (release tag `1.2.3-2` — §3's
  serial rule) mirrors the serial-carrying tag —

  ```yaml
  platforms:
    x86_64-linux-gnu:
      artifact: metanorma-1.2.3-linux-gnu-x86_64.tfs
      sha256: "…"
      oci: tfs+oci://ghcr.io/tebako-packages/metanorma:1.2.3-2-linux-gnu-x86_64
  ```

  — while the row version stays `1.2.3` and the row's `release.ref`
  moves to `…:1.2.3-2`: the registry's serial-rebuild law, on both
  lanes at once.

- **Write-once (the release-immutability rule transferred, spec 13
  §2a):** publish refuses to point an existing tag at a DIFFERENT
  digest — `OciTagConflict` (69) naming the tag and both digests.
  Re-publish of identical bytes is the idempotent skip, as today. The
  rule is PER TAG: a serial rebuild publishes under the serial-carrying
  tag (§3's serial rule), so the repair never moves the bare-version
  tag it supersedes — write-once and serial repairs compose with no
  escape hatch. Tags
  are mutable in the OCI model; tebako treats them as immutable by
  policy, and withdrawal stays `status: withdrawn` (spec 04 §2), never
  a tag delete. **The signature-sibling refinement (2026-12-08
  amendment, tebako#1211):** a §3 signature sibling's tag derives from
  the SIGNED blob's digest, and an OpenPGP signature is not
  reproducible (it stamps the creation time), so a publish resumed
  after a partial one re-signs the identical blob and the fresh `.asc`
  bytes give the tag a different manifest — the digest-only question
  dead-ends (the tebako-packages/metanorma#220 incident). For
  `ArtifactClass::Signature` the question is therefore asked of the
  subject, verified against the keyring: when the standing manifest's
  `signature_subject` AND `signature_keyid` equal the attempted ones
  AND the standing `.asc` blob verifies over the attempted payload
  bytes with the publisher's own keyring, the registry already holds a
  valid attestation over exactly these bytes — the idempotent skip,
  journaled. An annotation match whose blob does NOT verify (a tampered
  or torn standing attestation) is the named conflict — never a blind
  skip. **`--re-attest` (the deliberate supersede, scoped to the
  signature class):** a rotation or a repaired standing attestation
  moves signature-class tags only — NEVER a payload tag — and the move
  is journaled with both digests; the signature-class conflict message
  names the re-attest path. A pinned signature creation time is
  REJECTED (it would make "identical bytes" true by changing what the
  signature asserts).
- **Feedstock adoption is additive and non-disruptive:** the publish
  invocation gains the flag; without it, bytes, rows, and workflows are
  exactly today's. Pre-OCI readers ignore the `oci:` field (spec 37
  §2's forward-compat leniency for unknown registry keys).
- Runtime factories: the tebako-release publish leg pushes the §3
  bundle artifact + shard annotation + signature artifact per leg on
  bundle-era lines (spec 36 §6's topology unchanged — the OCI push is
  the same invocation's second sink, and the line-shard escape hatch is
  RETIRED on OCI-published lines: there is no ceiling to shard
  against). The factory-side wiring lives in the factory repos; the
  wire shape is §3's and lands with the product PRs.

## 8. Security and trust invariants

- **HTTPS-only (locked).** A non-`https` OCI URL fails at parse/fetch
  with `OciInsecureTransport` (65) — there is no insecure-registry
  spelling and there never will be (spec 04 §4's no-verify-off law).
  The single carve-out is LOOPBACK (`localhost`, `127.0.0.0/8`,
  `::1`) over plain HTTP, existing for the §9 test fixture and local
  development; it can never name a remote host.
- **Loopback TLS override (`TEBAKO_OCI_LOOPBACK_SCHEME`).** Loopback
  defaults to plain HTTP; a loopback registry serving TLS under an
  internal CA (a local zot or Harbor in tests and hermetic setups)
  selects TLS with `TEBAKO_OCI_LOOPBACK_SCHEME=https`. Only `http` and
  `https` are accepted (trimmed, ASCII case-insensitive); any other
  value on a loopback host is the named `OciLoopbackSchemeInvalid`
  (65). Remote hosts ignore the variable and are always `https`. When
  the override selects `https`, loopback plain-HTTP token realms and
  upload `Location`s are refused like any other non-TLS URL — an
  https session never downgrades.
- **TLS roots ride tebako-http's one agent** (spec 04 §4): webpki-roots
  default, `TEBAKO_TLS_PLATFORM_ROOTS`, additive `extra_ca` — internal
  registries under an enterprise CA are the `extra_ca` case, and the
  proxy policy (CONNECT, 407 naming) applies to token and blob calls
  alike. No second client anywhere in the adapter.
- **Signature strictness is spec 09's, unchanged:** a declared
  signature verifies strict (71 invalid / 72 untrusted keyid, the
  primary-keyid resolution of spec 09 §9 included); a declaration
  whose `.asc` artifact does not fetch is the invalid-signing-state 71;
  unsigned fetches warn loud + journal and fail closed under
  `TEBAKO_REQUIRE_SIGNED=1`; `require_signed` on the book entry binds
  OCI rows exactly as git-host rows (spec 37 §2.2). The store markers
  keep their semantics — verification at fetch/install, never per run.
- **Trust-anchor equivalence (locked):** the layer digest IS the
  artifact sha256. A registry row's `sha256` pin, a `?sha256=`
  reference pin, and the layer descriptor must agree or the fetch fails
  (70) — three spellings of one anchor, never three anchors.

## 9. Failure semantics, offline, and the named errors

`TEBAKO_OFFLINE=1` is cache-or-named-error per adapter: cached store
entries serve; any manifest/tag resolution is the named offline
refusal. The plan-cancel law (spec 05 §6) makes every partial pull —
manifest half-read, blob half-streamed, signature missing — invisible:
tmp files dropped, nothing renamed, the first named error surfaced.

| Name | Exit class | Moment |
|------|-----------|--------|
| `Invalid` (re-scoped; OCI reasons) | 65 usage | parse: uppercase repo, bad tag/digest, `:tag`+`@digest`, bare `tfs:oci:` (steers to the hosted form) |
| `OciInsecureTransport` | 65 | non-HTTPS registry URL off loopback |
| `OciLoopbackSchemeInvalid` | 65 | `TEBAKO_OCI_LOOPBACK_SCHEME` carries a value other than `http` / `https` on a loopback host |
| `DockerConfigMalformed` | 65 | the docker-config fallback consulted and unparsesable |
| `DockerCredentialHelperUnsupported` | 65 | a `credHelpers`/`credsStore` entry would answer — the no-shell-outs steer |
| `OciManifestNotFound` / `OciBlobUnknown` | 69 unavailable | `NAME_UNKNOWN` / `MANIFEST_UNKNOWN` / `BLOB_UNKNOWN` / `TAG_INVALID` mapped by name |
| `OciArtifactMalformed` | 69 | §3 shape violation — ≠1 layer, foreign `artifactType`, missing required annotation |
| `OciTokenChallengeInvalid` | 69 | malformed or Basic-only `WWW-Authenticate`; unusable token endpoint |
| `OciCrossHostAuthRefused` | 69 | challenge realm host ≠ registry host and no book entry covers the realm — steer: add a tier-2 `host:` entry |
| `CredentialRequired` (reused) | 69 | 401/403 with no usable credential — names registry + env var looked for |
| `OciAdapterDisabled` | 69 | `tfs+oci:` reached a build with the `oci` feature off (§10) |
| `OciTagConflict` | 69 | publish: tag exists at a different digest — write-once |
| `Sha256Mismatch` (reused) | 70 integrity | pin/layer/bytes disagreement — nothing cached |
| spec 09 classes | 71 / 72 | signature invalid / signer untrusted / declared `.asc` unfetchable |

Each maps to exactly one CI tier's assertion; none is a fallback.

## 10. Capability gating (spec 04 §3's general rule, applied)

The adapter is a cargo feature `oci` on tebako-resolve (backing the new
`tebako-oci` client crate) — default ON for the toolchain (tebako CLI,
tebako-shim, tfs CLI), OFF for the size-gated tebako-bootstrap, where a
`tfs+oci:` reference fails closed with the named `OciAdapterDisabled`
(the `GitAdapterDisabled` precedent: steer to managed mode). The
bootstrap's own runtime base stays the spec 05 §2 default +
`TEBAKO_RUNTIME_MIRROR` (https/file) — OCI runtime distribution enters
through the toolchain's registry-derived channel, and the 3 MiB gate
never pays for it.

## 11. Migration and coexistence (locked)

- **Dual publish is the norm during migration:** the same bytes ride
  the git-host release AND the OCI repo from one publish invocation;
  the row carries both locators. The `sha256` pin binds both — a mirror
  serving different bytes is a 70, so the channels can never silently
  diverge.
- **Channel selection is DECLARED, never probed.** The primary
  `release.ref` resolves by default (today's behavior, unchanged bit
  for bit). A registry-book entry MAY declare `channel: oci` (spec 37
  §2's config model): rows then resolve through their `oci:` field, and
  a row lacking one is a named error naming the row — fail-closed,
  never a fallback to the primary. There is no both-fetch, no
  race-the-channels, no failover.
- **The ambiguity law is untouched.** A payload name in an OCI-hosted
  registry AND a git-host registry is `AmbiguousRegistries` exactly as
  spec 37 §3 (the `oci:` row field is not a registry and adds no
  ambiguity axis); origin binding (spec 37 §7) confines version chains
  to the resolving registry and records the channel in the origin
  marker; a rebind across channels follows the same explicit reinstall
  + journaled `origin-rebind` discipline.

## 12. Test plan (the tiers of spec 14; each failure above maps to one tier)

- **Unit** (tebako-resolve): the §2 grammar — round-trip
  parse/display for every form (tag, digest, both pins, port,
  loopback, IPv6), every malformed class by name; tag and signature-tag
  derivation (the §3 serial rule included: a serial-carrying release
  tag derives the serial-carrying payload tag, any other shape the bare
  version base); the §3 annotation map; challenge parsing; docker-config
  parsing and the helper refusal; the credential chain order
  (tier-1 confinement into OCI hosts, realm-host lookup).
- **Property** (proptest, the crate's existing harness): arbitrary
  valid references round-trip; arbitrary garbage never panics and never
  parses silently (a named error, always); tag derivation injective per
  (version, triplet).
- **Contract** (the Transport mock, canned distribution-API answers):
  challenge→token→manifest→blob happy path; the error-code map
  (`NAME_UNKNOWN`→`OciManifestNotFound`, …); media-type/shape refusals;
  cross-host realm refusal; token re-challenge-once; store-equivalence —
  an install from OCI and from `file://` of the SAME bytes yields
  identical store records except the origin marker (the parity arm of
  spec 00 invariant 8).
- **E2e** (`ci/`, tiered): a **zot fixture** — a pinned zot binary (CI
  tooling, fetched at workflow time, never a shipped dependency)
  configured in-tmp on `127.0.0.1:<port>` over plain HTTP, exercising
  exactly the §8 loopback carve-out. A second **TLS/internal-CA leg**
  runs zot on `127.0.0.1:<port>` with a certificate signed by a
  generated CA: `TEBAKO_EXTRA_CA` trusts the CA,
  `TEBAKO_OCI_LOOPBACK_SCHEME=https` selects TLS on the loopback host,
  and publish → install succeeds; the same install without the CA is
  refused (never a silent downgrade to plain HTTP), and a malformed
  override value is `OciLoopbackSchemeInvalid` (65). Legs: publish payload + signature
  → `add-registry` over OCI → install → run the entrypoint;
  digest-pinned pull; offline refusal; `TEBAKO_REQUIRE_SIGNED=1`
  pass/fail; tag write-once conflict on re-publish; a serial-tag
  publish derives the serial-carrying tag and never conflicts with the
  bare-version tag; the signature sibling's refinement (§7, tebako#1211)
  — a resumed publish skips a standing `.asc` tag whose annotation match
  verifies over the payload with the publisher's keyring, a tampered
  standing attestation conflicts, `--re-attest` moves signature-class
  tags only (never a payload tag), and the signature-class conflict
  message names the re-attest path; (with spec 36) the
  runtime-bundle leg — factory-shaped bundle push → dispatch-time
  runtime fetch → run. The additive attachment legs: publish → discover
  (Referrers API when the registry answers 200, sibling digest-tag
  fallback otherwise) → verify trust unchanged → tamper an attachment
  and verify trust classification unchanged; `tebako oci attachments`
  lists and collects. A nightly live-GHCR smoke leg mirrors the
  existing live-GitHub legs.

## 13. Open questions (each with this spec's recommendation)

1. **The issue's `tfs:oci:` sketch vs `tfs+oci://`.** Recommended and
   locked: `tfs+oci://` — spec 37 §4 puts every explicit host in the
   `tfs+<svc>://` shape, and `tfs:<svc>:` names a canonical SaaS host,
   which OCI deliberately lacks. The bare form is the teaching refusal.
2. **Referrers API for signatures — resolved 2026-12-28 (tebako#1355
   survey).** Signatures remain sibling digest-tags (locked, §3);
   referrers NEVER carry trust. SBOM/provenance/VEX are an additive
   mirror attached to the manifest digest via the OCI v1.1 Referrers
   API when the per-registry capability probe answers 200, with the
   deterministic sibling digest-tag fallback otherwise (both tags
   pushed; no verifier depends on referrers; tampering an attachment
   never affects trust).

   **2026 registry conformance matrix (referrers capability):**

   | registry | referrers status | how established | tebako behavior |
   |---|---|---|---|
   | **zot** (pinned v2.1.21 in `ci/oci-zot-e2e.sh`) | **verified locally** — capability probe + Referrers API leg executed on loopback in the e2e harness (result recorded by the script's probe) | executed in this workspace's e2e (real zot binary, sha256-pinned) | `subject` descriptor + Referrers listing; sibling tags also pushed |
   | GHCR | documented/assumed — not verified locally (no credentialed GHCR in the hermetic harness) | vendor documentation; unverified here | runtime probe: referrers when 200, sibling-tag fallback on 404/405 |
   | Harbor | documented/assumed — not verified locally | project documentation; unverified here | runtime probe: referrers when 200, sibling-tag fallback on 404/405 |
   | ACR | documented/assumed — not verified locally | vendor documentation; unverified here | runtime probe: referrers when 200, sibling-tag fallback on 404/405 |
   | ECR | documented/assumed — not verified locally | vendor documentation; unverified here | runtime probe: referrers when 200, sibling-tag fallback on 404/405 |
   | GitLab CR | documented/assumed — not verified locally | project documentation; unverified here | runtime probe: referrers when 200, sibling-tag fallback on 404/405 |

   Only zot is enabled/verified in this repository's tests; every other
   registry is handled by the same runtime capability probe, so a
   registry without the API falls back to sibling digest-tags and a
   registry with it lists the mirrors. No verifier depends on
   referrers; no new default host or service exists.
3. **docker `credHelpers`/`credsStore`.** Recommended and locked:
   refuse by name (65). Helpers are process shell-outs; invariant 1
   admits no exception, and the env-indirection book already expresses
   every static case.
4. **Plain-HTTP internal registries.** Recommended and locked: refuse;
   loopback only. Internal CAs are the `extra_ca` feature's case (spec
   04 §4) — an insecure-registry knob would be the verify-off spelling
   that spec bans.
5. **`?sha256=` on `tfs+oci:` references.** Recommended and locked:
   pins the ARTIFACT bytes (the layer blob), keeping the cross-class
   anchor vocabulary; `@sha256:` pins the manifest. Both fail-closed.
6. **Chunked/resumable blob upload.** Recommended: monolithic POST+PUT
   in v1 (bundles are ≲150 MB; tebako-http already carries
   `UPLOAD_TIMEOUT`); chunked upload lands only when a measured publish
   needs it.
7. **OCI as `TEBAKO_RUNTIME_MIRROR`.** Recommended: out of scope. The
   bootstrap keeps https/file bases (§10); OCI runtime distribution
   enters through the registry-derived toolchain channel.
8. **Tag mutability.** Recommended and locked: write-once by publish
   policy (`OciTagConflict`); the digest form is the pin; withdrawal
   stays `status: withdrawn`, never a tag delete. Serial repairs ride
   the serial-carrying tag (§3's serial rule, tebako#1114) — a repair
   is a new name, never a moved one. The ONE deliberate-move exception
   is `--re-attest` (§7's signature-sibling refinement, tebako#1211):
   a rotation or a repaired standing attestation moves signature-class
   tags only, never a payload tag, and the move is journaled.
9. **Image indexes for multi-triplet artifacts.** Recommended and
   locked: rejected (§3) — platform selection is the registry's
   declarative law; OCI's os/arch vocabulary cannot speak tebako
   triplets.
10. **One repo per payload vs shared repos.** Recommended: publisher
    policy (one repo per payload name is the convention); the grammar
    fixes only tag derivation, so no resolver behavior depends on the
    choice.

## 14. The OCI image layout — air-gap export, import, verify (tebako#1395)

Status: **SHIPPED** — `crates/tebako-oci/src/layout.rs` (the layout
writer, reader/verifier and named failure classes), `tebako oci
export|import|verify` (`crates/tebako-cli/src/oci.rs`), the verbatim
push (`tebako_oci::push::push_verbatim` + `tebako_resolve::oci::push_verbatim`),
the verbatim pull (`tebako_resolve::oci::fetch_artifact_full`), and
the schema `docs/spec/schemas/oci-layout.yaml`.

### 14.1 Why

Government/enterprise sites run an offline Harbor/zot mirror, and
carrying artifacts across a data diode needs the **OCI Image Layout**
format the registries import/export natively. The layout is a CARRIER
of the §3 artifacts: it introduces no artifact class and no media type
beyond the OCI image index and image manifest types the distribution
spec already owns, and it changes nothing on the resolve/fetch path
(§5) or the publish path (§7).

### 14.2 The layout (locked)

A standards-conformant OCI Image Layout directory:

```text
<layout>/
  oci-layout                          {"imageLayoutVersion":"1.0.0"}
  index.json                          OCI image index (schemaVersion 2)
  blobs/sha256/<64 hex>               content-addressed blobs: the empty
                                      config {}, every layer, every manifest
  tebako-layout.yaml                  the layout manifest sidecar (§14.3)
  tebako-layout.yaml.asc              its classical signature arm (--sign)
  tebako-layout.yaml.pqc.asc          its PQC arm (when the key carries one)
```

- **Every index entry is a §3 image manifest.** `index.json` is the OCI
  image index (`application/vnd.oci.image.index.v1+json`); each
  `manifests[]` descriptor carries `mediaType:
  application/vnd.oci.image.manifest.v1+json`, the manifest blob's
  `digest` and `size`, and the tag in
  `annotations["org.opencontainers.image.ref.name"]`. No image index
  entries and no `platform` fields (§3's rejection of indexes stands —
  per-triplet tags stay).
- **Tags are §3's, verbatim:** payload `<version>[-<triplet>]`, runtime
  bundle the bundle stem, registry index `latest`, signature
  `sha256-<signed blob hex>.asc` and `.pqc.asc`, blksum
  `sha256-<image hex>.blksum.json`, attachment
  `sha256-<subject manifest hex>.<suffix>`.
- **Every manifest is the §3 shape:** the canonical empty config blob
  (`application/vnd.oci.empty.v1+json` at `sha256:44136fa3…caaff8a`,
  the bytes `{}`) is present in the store, the artifact has exactly one
  layer whose digest IS the file's sha256, and attachments carry the
  OCI v1.1 `subject` descriptor naming a manifest the layout also
  carries.
- **Deterministic:** `oci-layout` and `index.json` are rendered with a
  fixed field order and entries sorted by ref name; no timestamps, host
  names or absolute paths. Two exports of the same entries are
  byte-identical.
- **Archive (`--archive <file.tar.gz>`):** packed in-process (no
  shell-out) with sorted entries, mtime `SOURCE_DATE_EPOCH` (0 when
  unset), uid/gid 0, modes 0755 (directories) / 0644 (files), gzip
  mtime 0, and the layout directory's name as the top-level directory —
  two packs of unchanged bytes are byte-identical. A layout archive is
  read back by extracting it in-process and locating the root
  (`oci-layout` + `index.json` at the root or inside a single top-level
  directory).

**Strictness over the layout spec's leniency (locked).** The OCI
image-layout specification permits readers to ignore an unknown index
`mediaType` and to tolerate blobs absent from the store (fulfilled by
an external blob store). The air-gap layout is a SELF-CONTAINED
carrier: `verify`, `import` and the layout-source `export` must serve
every entry from the layout alone, so an unknown index media type is
the named `OciLayoutUnknownMediaType` (65) and an absent blob is the
named `OciLayoutBlobMissing` (69) — ignoring either would be a silent
partial import, which spec 00 invariant 9 forbids.

### 14.3 The layout manifest sidecar (signed)

The OCI image-layout specification lets a layout carry additional
files; `tebako-layout.yaml` is tebako's — a deterministic YAML
enumeration (`docs/spec/schemas/oci-layout.yaml`) of the layout's
entries:

```yaml
schema_version: 1
kind: tebako-oci-layout-manifest
layout_version: "1.0.0"
artifacts:                      # sorted by tag
  - tag: 1.0-x86_64-linux-gnu
    class: payload              # payload|runtime-bundle|registry|signature|blksum|sbom|provenance|vex
    title: tool-1.0-x86_64-linux-gnu.tfs
    artifact_type: application/vnd.tebako.tfs.v1
    manifest: "sha256:<64 hex>"
    manifest_size: 1234
    layer: "sha256:<64 hex>"
    layer_size: 5678
    subject: "sha256:<64 hex>"  # optional — attachments only
```

- Every export writes the sidecar (regenerated over the COMPLETE layout
  — an additive export refreshes it). `--sign` signs it through the
  `tebako sign` engine (`tebako-pkg`'s `sign_files`): the classical arm
  `tebako-layout.yaml.asc`, plus `tebako-layout.yaml.pqc.asc` when the
  key carries a PQC arm or `--pqc-key`/`--pqc-key-file` names one. The
  key flags are `--key`/`--key-file`/`--pqc-key`/`--pqc-key-file`
  (`tebako sign`'s own spellings; absent `--key` = the press-local
  key).
- The sidecar never replaces the per-artifact signature siblings
  (§3): it is the layout's enumeration and tamper seal, verified
  alongside them.

### 14.4 `tebako oci export`

```text
tebako oci export <tfs+oci://… | <artifact> | <layout>>... --layout <dir>
                  [--archive <file.tar.gz>] [--tag <tag>] [--class <c>]
                  [--triplet <triplet>] [--subject-sha256 <hex>]
                  [--keyid <keyid>] [--shard <file>]
                  [--sign [--key <keyid> | --key-file <path>]
                          [--pqc-key <keyid> | --pqc-key-file <path>]]
                  [--json]
```

Sources (repeatable — one layout carries a payload and its runtime
bundle, say; `--tag`/`--class`/`--triplet`/`--subject-sha256`/`--keyid`/`--shard`
name ONE local artifact):

- **A `tfs+oci://<host>/<repo>[:tag|@digest]` reference.** The artifact
  is pulled with its manifest bytes and layer VERBATIM
  (`fetch_artifact_full`) and placed under its tag. For a primary class
  (payload, runtime bundle, registry index) its siblings are probed
  and, when present, placed under their §3 tags: the signature tags
  `sha256-<layer hex>.asc` and `.pqc.asc`, the blksum tag
  `sha256-<layer hex>.blksum.json`, and the additive attachments
  (`list_attachments`; each fetched by its manifest digest and placed
  under `sha256-<subject manifest hex>.<suffix>`). A sibling the
  registry does not serve (`OciManifestNotFound`) is simply absent; any
  other failure propagates by name. A digest-selected source derives
  its tag from the §3 annotations (payload version/triplet, the bundle
  stem, `sha256-<subject hex>.asc`, …); a tag it cannot derive is a 64
  error asking for an explicit `:tag`.
- **A local artifact file.** The class comes from `--class` or the
  file name (`.tfs` payload; `.tar.gz`/`.tgz` runtime-bundle;
  `.yaml`/`.yml` registry; `.asc` signature; `.blksum.json` blksum;
  `.cdx.json` sbom; `.intoto.json` provenance; `.vex.json` vex; anything
  else is a 64 error naming the list):
  - payload: the embedded `/__tpkg__/manifest.yaml` is the annotation
    source — the exact mirror `publish` writes (`org.tebako.name`
    /`.version`/`.kind`/`.triplet`/`.entrypoints`/`.runtime-requirement`);
    an image with no embedded manifest is the named 65 error. Tag:
    `--tag`, else §3's `<version>[-<triplet>]`.
  - runtime bundle: `--shard <file>` carries the spec 36 §3 per-package
    shard JSON verbatim into `org.tebako.runtime.shard` (required — the
    resolver's shard ride, §5.4); tag: `--tag`, else the bundle stem.
  - signature: `--subject-sha256` (the signed blob's digest) and
    optional `--keyid` fill the §3 signature annotations; the tag is
    the sibling digest-tag (`.pqc.asc` titles take the PQC tag).
  - blksum / sbom / provenance / vex: `--subject-sha256` (the image
    blob's / the subject manifest's digest) fills the subject
    annotation; the tag is the sibling digest-tag.
- **An existing layout directory or layout archive.** Verified (§14.5's
  structural checks) and copied verbatim into the destination — no
  network. Exporting a layout onto itself is a 64 refusal. The archive
  tail of a nested artifact sits under the same rule (an existing layout
  is copied; a gzipped non-layout — a runtime bundle — is a local
  artifact).

`--sign` signs the layout manifest sidecar (§14.3). For a LOCAL payload
or runtime-bundle source it ALSO signs the artifact bytes and places
the signature sibling artifacts (`sha256-<blob hex>.asc`, plus
`.pqc.asc` when the key carries a PQC arm) — the same artifacts
`publish --sign` places, so an air-gapped registry imported from the
layout can serve `TEBAKO_REQUIRE_SIGNED=1` installs. Export into an
existing layout is additive: index entries merge, and a ref name naming
a different manifest digest is `OciLayoutMalformed` (65), never an
overwrite.

### 14.5 `tebako oci verify`

```text
tebako oci verify --layout <dir|archive> [--require-signed] [--json]
```

Strictly offline: no transport is constructed, the command is
read-only (it never writes the store or the network configuration), and
the trust keyring is `$TEBAKO_HOME`'s. Every check is fail-closed by
name, and `--require-signed` (or `TEBAKO_REQUIRE_SIGNED=1`) turns each
unsigned note into the named refusal:

1. `oci-layout`: present, valid JSON, `imageLayoutVersion` 1.0.0 —
   else `OciLayoutMalformed` (65).
2. `index.json`: an OCI image index; every descriptor `mediaType` must
   be `application/vnd.oci.image.manifest.v1+json` — else
   `OciLayoutUnknownMediaType` (65); every descriptor must carry a
   `sha256:<64 hex>` digest, a size and the ref-name annotation; two
   descriptors naming one ref with different digests are
   `OciLayoutMalformed` (65).
3. Every manifest blob: present (`OciLayoutBlobMissing`, 69), hashes to
   its digest and matches its size (`Sha256Mismatch`, 70), parses under
   the §3 shape law (`OciArtifactMalformed`, 69); the canonical empty
   config blob is present and hashes to `{}`; every layer blob is
   present, digest-verified and size-checked; every attachment
   `subject` names a manifest the layout carries (`OciArtifactMalformed`,
   69).
4. Signature artifacts (class `signature`):
   `org.tebako.signature.subject` names the signed blob's digest; the
   subject blob must be a layer of the layout; the `.asc` / `.pqc.asc`
   bytes verify over the subject bytes against the trust keyring —
   invalid is `OciLayoutSignatureInvalid` (71), an untrusted signer
   `OciLayoutSignerUntrusted` (72), a PQC arm this build cannot verify
   a note (or `OciLayoutPqcUnverified`, 71, under `--require-signed`).
   Every primary artifact (payload, runtime bundle, registry index)
   must be covered by a verified signature artifact under
   `--require-signed` — else `OciLayoutSignatureMissing` (71); without
   it, an uncovered artifact is the loud `unsigned` note and the
   document's `status` is `unsigned`.
5. The layout manifest sidecar, when present: parses as
   `tebako-oci-layout-manifest` schema 1 — else `OciLayoutMalformed`
   (65); must list EXACTLY the layout's entries (tag, class, title,
   artifact type, manifest + layer digest and size, subject) — else
   `OciLayoutManifestMismatch` (70); its `.asc` / `.pqc.asc` arms
   verify like the signature arms above (`OciLayoutSignatureInvalid` 71 /
   `OciLayoutSignerUntrusted` 72 / `OciLayoutPqcUnverified` 71). Under
   `--require-signed`, an absent sidecar is `OciLayoutManifestMissing`
   (71) and an unsigned sidecar `OciLayoutSignatureMissing` (71).

Exit 0 when every check passes. The `--json` document's `status` is
`verified` when every primary artifact is signed AND the sidecar is
verified, else `unsigned` with the reasons in `notes`.

### 14.6 `tebako oci import`

```text
tebako oci import --layout <dir|archive>
                  (--to tfs+oci://<host>/<repo> | --offline-store <dir>)
                  [--json]
```

Exactly one destination is required. The WHOLE layout passes §14.5's
structural checks (1–3) before the first write: a digest mismatch, a
missing blob, an unknown media type or a malformed manifest imports
NOTHING — never partially. Signature verification is `verify`'s verdict
and the installing client's fetch-time law (§8): an air-gapped
destination need not hold the signer's key to carry bytes.

- **`--to tfs+oci://<host>/<repo>`** — a repository only (a tag, digest
  or `?sha256=` in `--to` is a 64 refusal; every entry keeps its own
  tag). Every entry is pushed VERBATIM (`push_verbatim`): the manifest
  blob is placed byte-identical, so its manifest digest — the
  `@sha256:` pin and the sibling digest-tags' key — survives the round
  trip. The write-once rule is the publish path's: a tag already naming
  the identical manifest bytes is the idempotent skip (nothing
  uploads); anything else is `OciTagConflict` (69), never a move.
  Order: subject-bearing artifacts first (payload, runtime bundle,
  registry, signature, blksum), then the attachments carrying a
  `subject` descriptor (a registry validates the subject manifest
  exists first), tag-sorted within. A transport failure mid-import is
  resumable: re-running skips the identical tags.
- **`--offline-store <dir>`** — materialize a TEBAKO_HOME-shaped store
  tree (spec 05 §3's grammar) for a site with no registry:
  - payload → `payloads/<name>/<version>.tfs` (0444) with
    `<version>.tfs.sha256` (the hex digest), `<version>.tfs.origin`
    (`oci-layout@sha256:<manifest digest>`) and the
    `<version>.manifest.yaml` mirror (the embedded manifest copy). The
    `org.tebako.name` / `org.tebako.version` annotations are the key
    (absent → `OciArtifactMalformed`, 69).
  - runtime bundle → `runtimes/ruby-<lv>-<ver>-<triplet>/` unpacked per
    spec 36 §4 against the `org.tebako.runtime.shard` annotation — exe
    0755 + the `sha256`/`origin` markers, the env image 0444 + its
    `<name>.sha256`/`<name>.origin` markers, a declared windows DLL
    under its `install_as`, and `manifest.json` = the shard normalized
    to the one-entry array — a cache-hit entry for the runtime
    resolvers (spec 05 §3).
  - signature siblings and the registry-only classes (registry index,
    blksum, attachments) have no store slot: reported in `skipped[]`
    with the reason, never silently dropped.

### 14.7 Failure semantics and named errors

| Name | Exit class | Moment |
|------|-----------|--------|
| `OciLayoutMalformed` | 65 | not a layout; bad `oci-layout` / layout version / `index.json`; duplicate ref name; a descriptor size disagreeing with its blob; an additive export re-adding a ref with a different digest; an unreadable sidecar |
| `OciLayoutUnknownMediaType` | 65 | an index descriptor's `mediaType` is not an OCI image manifest (§14.2's strictness) |
| `OciLayoutBlobMissing` | 69 | a descriptor (or the canonical empty config) names a blob absent from `blobs/sha256/` |
| `OciArtifactMalformed` (reused) | 69 | a manifest fails the §3 shape law; an attachment's `subject` is not a layout manifest; a signature names a subject the layout does not carry |
| `Sha256Mismatch` (reused) | 70 | a blob's bytes disagree with the digest (manifest, layer, config or empty config) |
| `OciLayoutManifestMismatch` | 70 | the sidecar's enumeration disagrees with the layout's entries |
| `OciLayoutSignatureInvalid` | 71 | a signature arm (artifact or sidecar) fails verification |
| `OciLayoutSignatureMissing` | 71 | `--require-signed`: an uncovered primary artifact, or an unsigned sidecar |
| `OciLayoutManifestMissing` | 71 | `--require-signed`: no sidecar beside the layout |
| `OciLayoutPqcUnverified` | 71 | `--require-signed`: a PQC arm present but this build cannot verify it |
| `OciLayoutSignerUntrusted` | 72 | a signature arm's signer is not in the trust keyring |
| `OciTagConflict` (reused) | 69 | `import --to`: a tag already names a different manifest |

### 14.8 JSON documents

`--json` writes the `oci_layout_schema: 1` document alone on stdout
(the banner moves to stderr):

- `export`: `command: "export"`, `layout`, `archive` (or null),
  `layoutManifest` (`file`, `sha256`, `signed`, `keyid`, `pqcKeyid`),
  `artifacts[]` (tag, class, title, artifactType, manifestDigest,
  manifestSize, layerDigest, layerSize, subject, signature, signer),
  `notes[]`.
- `verify`: `command: "verify"`, `layout`, `status`
  (`verified`/`unsigned`), `artifacts[]` (as above, `signature` =
  `verified`/`unsigned`/`n/a`), `signatures[]` (tag, subject, arm,
  keyid, digest), `layoutManifest` (`state`
  `verified`/`unsigned`/`absent`, `keyid`, `pqcKeyid`), `notes[]`.
- `import`: `command: "import"`, `layout`, `destination` (`to` |
  `offlineStore`), `imported[]` (tag, class, manifestDigest, origin,
  skipped), `materialized[]` (class, name, version, path), `skipped[]`
  (tag, class, reason).

### 14.9 Test plan

- **Unit** (`tebako-oci` `layout::tests`): conformant write + verify,
  byte-determinism of `index.json` regardless of insertion order,
  tampered blob / tampered manifest (`Sha256Mismatch`), missing blob
  (`OciLayoutBlobMissing`), unknown media type
  (`OciLayoutUnknownMediaType`), not-a-layout (`OciLayoutMalformed`),
  an attachment without its subject (`OciArtifactMalformed`), a
  signature artifact verbatim round trip through `add_manifest`,
  duplicate ref names. `push::tests` covers `push_verbatim` (verbatim
  manifest PUT, idempotent skip, `OciTagConflict`, layer disagreement).
- **Integration** (`tebako-cli` `tests/oci_layout.rs`): local payload
  export + `--sign` + offline `verify --require-signed`; unsigned
  status and the `--require-signed` refusal by name; deterministic
  archive and archive round trip; the tamper matrix (blob, missing
  blob, media type, sidecar, forged signature, not-a-layout) with its
  exact exit codes; `--offline-store` materialization of a payload and
  a runtime bundle (the machine cache scan sees the runtime entry);
  `import --to` refusals and the verify-before-push rule.
- **E2e** (`ci/oci-zot-e2e.sh`): export from a loopback zot → verify
  offline → import into a second loopback zot → install through the
  `channel: oci` book entry with the first zot stopped; the tampered
  layout fails named.

## 15. Migration interop — foreign images and packagers into payload slices (tebako#1460)

§14 carries tebako artifacts across an air gap. This section is the
OTHER direction: a standard OCI image (docker/OCI build tooling), a
PyInstaller one-file archive or an AppImage becomes a payload `.tfs`
slice — and a payload slice becomes a standard OCI artifact carrying
its SBOM referrer. One verb family, `tebako oci import|export`.

### 15.1 Why

Container users and users of other packagers have no migration path
into or out of tebako payloads. §3's shape law makes tebako's OWN
artifacts one-layer/empty-config (the file IS the artifact); a foreign
image is a different shape — an image config plus N tar layers with
whiteouts. Import reads that shape; export writes the tebako shape. The
two never blur: an imported image becomes an ordinary payload slice
(its own in-image L1 manifest is the authority from then on), and an
exported payload is a §3 artifact §14 already owns.

### 15.2 `tebako oci import --image <src> --out <slice.tfs>`

`<src>` is one of: an OCI image layout **directory**, a layout
**archive** (plain `.tar` or gzip `.tar.gz` — the format is sniffed by
magic, never by name), or a `tfs+oci://<host>/<repo>[:tag|@digest]`
reference. `--name`, `--version` override the derived identity;
`--entry <in-image path>` overrides the entrypoint the image config
names.

The layout is read through the §14.2 reader (blob digests and sizes
verify). The first index entry whose blob is an OCI image manifest
(`application/vnd.oci.image.manifest.v1+json`; nested indexes and
non-manifest media types are skipped, and the named refusal
`OciImportUnsupportedImage` applies when nothing qualifies) selects the
image. Two lanes:

- **The payload-artifact lane.** The manifest's `artifactType` is
  `application/vnd.tebako.tfs.v1` — a tebako payload artifact (what
  `tebako oci export` writes). The §3 shape law validates, the one
  layer's bytes are the slice **verbatim**: no extraction, no rewrite,
  the imported file hashes to the exported layer digest. The embedded
  manifest is read back for the report's identity/entrypoint.
- **The OCI-image lane.** The manifest is a generic image:
  - The config descriptor must carry
    `application/vnd.oci.image.config.v1+json`
    (`OciImportUnsupportedConfig` otherwise).
  - Every layer's media type must be
    `application/vnd.oci.image.layer.v1.tar` or
    `application/vnd.oci.image.layer.v1.tar+gzip`. Anything else —
    zstd, nondistributable/foreign — is `OciImportUnsupportedLayer`:
    the toolchain applies the two tar forms in-process (omnizip gzip +
    the tar crate) and names the rest rather than half-serving them.
  - Layers apply **in manifest order** into a staging tree. Whiteouts
    follow the OCI layer spec: `dir/.wh.<name>` deletes `dir/<name>`
    (file or tree) and `dir/.wh..wh..opq` empties `dir` before the
    layer's own entries land (a layer's whiteouts are applied before
    its entries). An entry that escapes the tree (`..` segment or an
    `unpack_in` refusal) is `OciImportUnsafePath`; an entry that is not
    a file, directory, symlink or hardlink (device, FIFO) is
    `OciImportUnsupportedLayer`. Nothing is extracted at import time
    beyond the staging tree: the slice is one LimniFS image.
  - **Entrypoint mapping** from the image config's `config` object:
    `Entrypoint` + `Cmd` when `Entrypoint` is declared, `Cmd` alone
    otherwise (the OCI/Docker default: with no ENTRYPOINT the first Cmd
    element is the program); `argv[0]` resolves to an in-image path —
    absolute as-is, a bare name searched in `/`, `/bin`, `/usr/bin`,
    `/usr/local/bin`, `/sbin`, `/usr/sbin`. No resolvable program is
    `OciImportNoEntrypoint` (an image config with no argv at all, or
    an argv naming no file in the tree). The entrypoint NAME is the
    program basename folded to the spec 07 §1a shim-name grammar
    (lowercased, foreign characters to `-`, leading `-` dropped,
    empty → `app`); `argv[1..]` become `args_default`.
    `Env` and `WorkingDir` have no field in the payload model — they
    ride `identity.annotations` as `oci.env` (a string list) and
    `oci.working_dir` (a string), the model's lossless k/v slot.
  - **Identity** derives from `--name`/`--version`, then the layout
    index's ref name (`<name>:<version>`), then the image config's
    `org.opencontainers.image.version` label; the version falls back to
    `0.0.0` and the name to the output file stem. `kind: app` (an
    import with no entrypoint is refused, never a data slice),
    `producer: {tool: tebako-oci-import, tool_version: <tebako>}`,
    `created` from the deterministic stamp (SOURCE_DATE_EPOCH, spec 52
    §3), placeholder digests the imager stamps.
  - The generated manifest is authored at
    `/__tpkg__/manifest.yaml`, validated through
    `PayloadManifest::from_yaml_authoring`, and the tree is imaged with
    the press recipe exactly (`limnifs`, spec 20 §5) — the tree hash is
    the imager's.
- **The registry lane** (`tfs+oci://…`): §5's fetch resolves a tebako
  payload artifact (`ShapeExpectation::Class(Payload)`) and the one
  layer's bytes become the slice — the same verbatim rule as the
  payload-artifact lane. A generic container image on a registry does
  not satisfy §3's shape law and is refused `OciArtifactMalformed` by
  name: container images travel as layouts, tebako artifacts as
  registry artifacts.

### 15.3 `tebako oci export <payload> --layout <dir> --referrers`

§14.4 already writes a local payload (`.tfs` file or pressed package)
as its §3 artifact — the payload layer's digest IS the slice's sha256,
the annotations mirror the embedded manifest's identity.
`--referrers` adds the **SBOM referrer** in the same layout:

- the subject descriptor is the payload manifest
  (`mediaType: application/vnd.oci.image.manifest.v1+json`, its digest
  and size — the §14.2 stored bytes);
- the SBOM bytes are the payload's embedded `/__tpkg__/sbom.cdx.json`
  when the image carries one, else the payload SBOM `tebako sbom
  <image>` generates (the one SBOM owner, spec 15 §8);
- the artifact is the `Sbom` class (`application/vnd.cyclonedx+json`),
  its annotations the subject's L3 mirror plus
  `org.tebako.sbom.subject`, its tag the sibling digest-tag
  `sha256-<payload manifest hex>.sbom.cdx.json` (spec 38 §3) — the
  same tag and annotations `tebako publish` attaches. `tebako oci
  verify --layout` resolves the subject link (§14.5).

Signature referrers stay `--sign`'s sibling artifacts
(`sha256-<layer hex>.asc`). Provenance referrers ride the publish path
(§13); a layout export carries the SBOM and the signature siblings.

### 15.4 Migration importers

- **`--from-pyinstaller <one-file executable>`**: the file must end with
  the 88-byte PyInstaller MEI cookie (`!8sIIII64s` big-endian: magic,
  package length, TOC offset, TOC length, pyvers, 64-byte pylib name).
  Absent → `PyInstallerCookieMissing` (a one-dir bundle or another
  packager's executable is not this shape). The cookie's bounds and the
  TOC's `!iIIIBB` rows (entry length, offset, compressed length,
  uncompressed length, compression flag, typecode, NUL-terminated name)
  are validated against the file → `PyInstallerArchiveMalformed` on any
  mismatch; compression flag 1 inflates the member's zlib stream in
  process (2-byte header + RFC 1951 DEFLATE through omnizip's decoder,
  preset-dictionary streams refused), flag 0 is stored. The slice: the
  original executable at `/bin/<name>` (the bootloader reads its own
  appended archive — it IS the entrypoint, the one runnable mapping the
  shape supports), every member decompressed under `/app/<member name>`;
  interpreter-metadata types (`n`/`o` runtime options, `d` dependency
  lists) are not payload files and are skipped with a note.
- **`--from-appimage <file>`**: refused by name, always, because every
  AppImage shape falls outside this toolchain's in-process readers:
  type 2 (`AI\x02` — a SquashFS payload) is
  `AppImageSquashfsUnsupported` (the tfs SquashFS backend is an
  optional, POSIX-only, mount-only C library — never the writer an
  extractor needs, and no second SquashFS reader is written, spec 00
  invariant 3); type 1 (ISO 9660) is `AppImageType1Unsupported`; a
  non-ELF file is `AppImageNotElf`; any other type byte is
  `AppImageUnsupportedType`. The advice names the supported path:
  repack as an OCI image layout and import that.

### 15.5 Failure semantics (names added by this section)

| Name | Exit class | Moment |
|------|-----------|--------|
| `OciImportUnsupportedImage` | 65 | the layout carries no OCI image manifest, or a tebako artifact of a non-payload class |
| `OciImportUnsupportedConfig` | 65 | the config descriptor's media type is not the OCI image config |
| `OciImportUnsupportedLayer` | 65 | a layer media type other than tar/tar+gzip; an unreadable tar stream; a device/FIFO entry |
| `OciImportUnsafePath` | 65 | a layer entry with a `..` segment or an unpack escape |
| `OciImportNoEntrypoint` | 65 | the image config names no argv, or its program is absent from the tree |
| `PyInstallerCookieMissing` | 65 | no MEI cookie at the end of the file |
| `PyInstallerArchiveMalformed` | 65 | cookie bounds, TOC row, compression flag or inflation disagree with the file |
| `AppImageNotElf` / `AppImageType1Unsupported` / `AppImageSquashfsUnsupported` / `AppImageUnsupportedType` | 65 | the AppImage shape (all refused by name) |

The `--json` document is the `oci_layout_schema: 1` family (`command:
"import"`, `lane`, `source`, `sourceKind`, `out`, `name`, `version`,
`sliceSha256`, `treeHash`, `entrypoint {name, path}`, `notes[]`).

### 15.6 Test plan

- **Unit** (`tebako-cli` `oci_interop::tests`): shim-name folding,
  in-image path normalization, the PyInstaller cookie absence.
- **Integration** (`tebako-cli` `tests/oci_interop.rs`): a two-layer
  foreign image (whiteout, Entrypoint + Cmd + Env + WorkingDir) imports
  into a limnifs slice whose tree mounts, whose whiteout applied and
  whose generated manifest carries the entrypoint, `args_default` and
  the Env/WorkingDir annotations; a plain-tar layout archive imports;
  `--name`/`--version`/`--entry` overrides; `export --referrers` →
  `verify` → `import` round trip with the layer digest = slice sha256
  and byte-identical recovery (the SBOM referrer's subject is the
  payload manifest); named refusals (`OciImportUnsupportedLayer` for
  zstd/nondistributable/octet-stream, `OciImportNoEntrypoint`,
  `OciImportUnsupportedImage`, the usage refusals); a synthetic
  PyInstaller one-file archive (stored + zlib members) imports with
  the bootloader as entrypoint and the members under `/app`, and a
  cookie-less / truncated file is refused by name; the AppImage shapes
  refused by name.
- **E2e**: a zot export/import leg through the existing
  `ci/oci-zot-e2e.sh` harness (a payload exported from a local slice,
  pushed, and imported back by `--image tfs+oci://…`).

## Implementation plan (spec PR first; each PR independently mergeable)

1. **PR 1 — the spec.** This document + `00-INDEX.md` entry + the
   registry JSON Schema's additive `oci:` field. No code.
2. **PR 2 — the pull path, end-to-end.** `tebako-oci` crate (model +
   auth + client), `Reference::Oci` grammar, fetch/pipeline
   integration, credential chain (docker fallback, realm confinement),
   registry-YAML-over-OCI (`add-registry`), the `oci` cargo feature +
   `OciAdapterDisabled`, and the full unit/property/contract tier +
   zot e2e pull legs. Readers accept and resolve `oci:` row fields
   (primary-ref resolution only; `channel:` declaration not yet).
3. **PR 3 — the publish path + mirror coexistence.** `tebako publish
   --oci` (artifacts, signature artifacts, write-once `OciTagConflict`,
   `oci:` row mirror write), the book's `channel: oci` declaration
   with fail-closed row errors, zot e2e publish→install→run legs,
   tebako.org tier-4 how-to (separate repo).
4. **PR 4 — runtime bundles over OCI.** Shard annotations, the
   `release_download_locator` OCI arm, dispatch-time runtime fetch
   through spec 37 §8's chain, e2e bundle legs. Sequenced with spec
   36's landing; if 36 slips, PRs 1–3 still deliver the full
   payload/registry value of the issue.
5. **PR 5 — the air-gap image layout.** §14: `tebako oci
   export|import|verify`, the `tebako-oci` layout writer/reader, the
   verbatim push/pull, the zot e2e air-gap legs (tebako#1395).
