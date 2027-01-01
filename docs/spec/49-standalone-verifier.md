# 49 — The standalone offline verifier: `tebako-verify`

**Status: SHIPPED** (`crates/tebako-verify`, bin `tebako-verify`). Owner:
`crates/tebako-verify` (library + binary); the verification rules are
shared with `tebako-cli` through the same crate (spec 14: no duplicated
verification rules). The embedded root constants are owned by
`crates/tebako-roots` (zero-dependency), re-exported by `tebako-signer`.
The air-gap configuration profile block it verifies inside a bundle and
the package completion certificate it verifies with `certificate` are
specified in spec 48 (`48-airgap-profiles-and-completion.md`).

## 1. The property

A receiving host (government / air-gapped / enterprise) has no tebako
installation, no package manager and no network. Verifying a delivered
bundle, completion certificate, compliance bundle, verdict or detached
signature must work from ONE small binary plus the bytes it is handed —
with **no store, no `TEBAKO_HOME`, no network, no shell-outs**.

```
tebako-verify bundle <dir|archive> [--anchors <file|dir>] [--json]
tebako-verify certificate <dir|archive> [--anchors <file|dir>] [--json]
tebako-verify compliance <bundle-dir|archive> [--anchors <file|dir>] [--json]
tebako-verify verdict <file|dir> [--anchors <file|dir>] [--json]
tebako-verify reproduce <file|dir> --artifacts <dir>
                       [--source-tarball <file>]... [--anchors <file|dir>] [--json]
tebako-verify signature --keyring <file> <artifact> [<asc>...]
                       [--anchors <file|dir>] [--json]
tebako-verify provenance <statement.json> [--artifact <file>]... [--json]
tebako-verify sigstore-bundle <bundle.json> [--artifact <file>]...
                       [--log-key <file>]... [--fulcio-root <file>]
                       [--require-anchored] [--json]
tebako-verify policy <bundle-dir|archive> [--anchors <file|dir>]
                       [--require-signed] [--require-provenance <source>]
                       [--require-cbom] [--require-csaf]
                       [--require-reproducibility] [--require-no-affected]
                       [--max-affected <n>] [--require-clean-vex]
                       [--out <file>] [--json]
tebako-verify --version | --help
```

`provenance`, `sigstore-bundle` and `policy` (spec 53): the in-toto
Statement v1 + SLSA Provenance v1.1 statement verifier, the offline
Sigstore bundle verifier (operator-pinned `--log-key` / `--fulcio-root`;
`anchored` reported honestly, `--require-anchored` refuses an unanchored
bundle at exit 72), and the machine-readable `policy_summary_schema: 1`
gate over a compliance bundle (`decision` allow/deny, exit 0 / 83).
Their exit codes reuse the named classes above (64 / 65 / 70 / 71 / 72 /
83); they add no exit code.

`reproduce` (spec 52 §3): verify a reproducibility verdict (the same
shape, evidence and signature checks `verdict` runs), then compare the
rebuilt artifacts named in `--artifacts` (bare names from the verdict's
`reproducibility.artifacts[]`) against the block's pinned digests and
render the `reproducibility_report_schema: 1` report (spec 52 §4) in
`result.reports` (`--json`) or as the human diff summary. The rebuild
itself is the documented external step (`tfs mkimage` at the pinned
`SOURCE_DATE_EPOCH`); the standalone binary links no image writer. Exit
0 reproduced; 83 a digest disagreement (`artifact-digest-mismatch` /
`source-pin-mismatch`); 65 a malformed or missing `reproducibility`
block; 74 a missing rebuilt artifact.

- The binary is size-gated at **< 3 MiB** (same discipline as the
  bootstrap: `opt-level="z"`, `lto="fat"`, one codegen unit,
  `panic="abort"`, `strip="symbols"`) on every release platform and is
  built in its **own cargo invocation** so feature unification with the
  toolchain never pulls librnp/Botan, gix/reqwest or the image writers
  into it (§6).
- No shell-outs; no system dependencies; no network stack linked.
- One storeless trust model: the embedded first-party roots plus the
  out-of-band `--anchors` inputs (§2).

## 2. Trust inputs

The trust set is exactly:

1. the **embedded first-party roots** — the v6 dual-mode anchor (spec 09
   §2) and its predecessor, the classical v4 root — carried by the
   zero-dependency `tebako-roots` crate (the ONE owner of the armored
   constants; `tebako-signer` re-exports them);
2. the **out-of-band anchors** given with `--anchors <file|dir>`:
   - armored PGP public key block(s) (one or more), and/or
   - **pinned fingerprints** — 40-hex v4 / 64-hex v6, one per line
     (whitespace/comma separated, `#` comments);
   - a directory is read file by file in sorted order (the pin-store
     `<FINGERPRINT>.pub` layout and any `.asc`/`.pgp`/`.pub` key files
     work).

A pinned fingerprint must name a key in the loaded set (an embedded root
or an anchor key); an unmatched pin is a named trust failure (72), never
a silent no-op. Pins guard against a mistaken or foreign key set; they
never remove trust from the embedded roots.

For `signature`, `--keyring <file>` is the trusted public key file and
is loaded exactly like an anchor key file.

There is **NO store**: `$TEBAKO_HOME`, the keyring directory, the trust
store and the pin directory of the CLI are never read. `TEBAKO_REQUIRE_SIGNED=1`
is honoured as a policy input only (an unsigned compliance bundle,
verdict or certificate is refused with 71).

## 3. The pure-Rust OpenPGP verification engine (the verify-only exemption)

**Decision record (tebako#1452, owner-locked 2027-01-01; spec 09 §12.2).**
RNP (rnp-rs / rnp-sys / rnp-src / botan-src) is the sole OpenPGP
implementation in the product, and the pure-Rust subset below is its ONE
documented exemption. Of the two options #1452 put to the owner —
converge this verifier onto librnp, or record a narrow verify-only
exemption — the owner's decision keeps the exemption. Converging means
linking the RNP stack into this binary (librnp + Botan is the chain that
makes `tebako-pkg` ~15 MB) and therefore raising the **< 3 MiB** gate
(§6) this artifact exists for, on an air-gapped receiving host that has
neither tebako nor a compiler (§1). Measured for the decision
(aarch64-apple-darwin, release profile, rustc 1.95.0): the binary is
1,300,592 bytes (~1.24 MiB) with the pure-Rust engine — well inside the
gate; the librnp + Botan chain is why `tebako-pkg` is ~15 MB.

The exemption is bounded, and each bound is enforced:

- **Verify-only.** The module parses OpenPGP bytes and verifies detached
  signatures. It exposes no signing, no key generation, no encryption
  and no key wrapping — there is no sign path in the crate at all; the
  toolchain signs through `tebako-signer` (librnp) only.
- **Algorithm allowlist.** Signature algorithms 22 (EdDSALegacy), 27
  (Ed25519), 30 (ML-DSA-65+Ed25519, RFC 9980 §5.2) and 31
  (ML-DSA-87+Ed448, the spec 09 §5c CNSA 2.0 arm); hash algorithms SHA-1
  (legacy), SHA-256, SHA-384, SHA-512. Every other algorithm is the named
  `unsupported` refusal — never reported as "invalid".
- **No OpenPGP crate.** The subset is built from crypto primitives
  already in the workspace tree (`ring`, `fips204`, `ed448-goldilocks`,
  `sha3`); no other OpenPGP implementation may enter the graph — the CI
  gate `.github/workflows/lib/check-openpgp-sole-rnp.rb` (fmt job)
  refuses every non-RNP OpenPGP crate, lockfile package and link
  directive (spec 09 §12.1).
- **Parity with librnp.** `crates/tebako-verify/tests/openpgp_parity.rs`
  mints v4 keys, v4 subkeyed keys, a v6 dual-mode key and the CNSA 2.0
  arm through librnp (rnp-rs, dev-only, POSIX-only) and verifies them
  through this engine — including tamper detection, the subkey binding
  rule and the composite both-arms-must-verify rule. A change to either
  engine keeps that suite green.

Any expansion of the subset beyond verify-only (a new algorithm, a
signing capability, a second OpenPGP crate) is a spec change that
returns to the convergence question, tracked in tebako#1471.

The shipped bootstrap cannot link librnp/Botan and stay under the gate
(that chain is why `tebako-pkg` is ~15 MB). `tebako-verify` therefore
verifies OpenPGP signatures with a pure-Rust engine
(`tebako_verify::openpgp`, `ring` for Ed25519 + SHA-1/256/384/512,
`fips204` for ML-DSA-65/87, `ed448-goldilocks` for Ed448 — no new crypto
family enters the build):

- ASCII armor (radix-64 + CRC-24) and old/new-format packet framing;
- v4 and v6 public key packets, fingerprints and key IDs (RFC 9580
  §5.5.4: v4 SHA-1 / low 64-bit keyid, v6 SHA-256 / high 64-bit keyid);
- v4 and v6 signature packets (binary document `0x00`, subkey binding
  `0x18` with embedded primary-key binding `0x19`, the v6 salt);
- the signature hash of RFC 9580 §5.2.4 (salt first for v6, the
  key-prefix hash for key-bound signatures, the `version || 0xFF ||
  length` trailer);
- signing algorithms: **22 EdDSALegacy** (Ed25519Legacy — the type both
  embedded roots carry), **27 Ed25519**, **30 ML-DSA-65+Ed25519**
  (RFC 9980 §5.2: a 32-octet Ed25519 key + 1952-octet ML-DSA-65 key, a
  64 + 3309-octet signature, both arms MUST verify over the OpenPGP
  digest; hash ≥ 256 bits) and **31 ML-DSA-87+Ed448** (the spec 09 §5c
  CNSA 2.0 arm: a 57-octet Ed448 key + 2592-octet ML-DSA-87 key, a
  114 + 4627-octet signature, both arms MUST verify; hash ≥ 256 bits);
- hash algorithms: SHA-1 (legacy), SHA-256, SHA-384, SHA-512; any other
  is the named `unsupported` refusal, never reported as "invalid";
- a subkey signs only through a valid binding signature by its primary
  (the embedded `0x19` back-signature is verified when present);
- classification: **Trusted** (valid and the issuer key/parent is in the
  trust set) / **Untrusted** (well-formed, issuer not in the trust set)
  / **Invalid** (does not verify or the subkey binding is invalid).

Parity with librnp is proven by `crates/tebako-verify/tests/
openpgp_parity.rs` (the exemption's parity bound, above): rnp-rs mints
v4 keys, v4 subkeyed keys, a v6 dual-mode key (classical + RFC 9980
composite) and the CNSA 2.0 arm, signs with every arm, and the pure-Rust
engine verifies them — including tamper detection and the composite
both-arms-must-verify rule. The rnp dependency is dev-only and
POSIX-only (like the bootstrap's chain tests); the shipped binary
carries no librnp.

The `tebako-verify` library crate is the ONE owner of the bundle,
compliance, verdict and certificate verification rules. `tebako-cli`
links the same crate (`bundle::verify`, `compliance::verify`,
`completion::verify` → `certificate::verify`, `evidence::verify_local`)
and supplies the librnp engine (`tebako_cli::rnp_verify`) and the store
keyring, so the CLI and the standalone binary can never drift. The
bundle verifier's profile check takes a caller-supplied checker (the
full CLI passes its fail-closed `tebako_cli::profile` validator; the
standalone passes the pure-Rust subset parser `DefaultProfileChecker`);
the certificate verifier takes the same keyring / signature-engine
seam.

## 4. Subcommands

### 4.1 `bundle <dir|archive>`

The spec 16 §6 offline bundle: `BUNDLE.yaml` descriptor,
`BUNDLE.files.yaml` per-file integrity manifest (sha256 + size per file,
symlink targets), the staged store's own trust anchors (every payload
image and runtime artifact against its `.sha256` marker / `sha256`
marker), no missing file, no extra file. A tampered or missing file is
70 (`EX_TEBAKO_SHA` class); a malformed descriptor/manifest is 65; an
unsafe archive entry (path traversal, absolute path, symlink escape) is
65 by the shared archive extractor.

When the bundle carries an applied configuration profile (spec 48 §1) the
verifier also checks the manifest's `profile:` block against the staged
`home/profile/profile.yaml` bytes (sha256), its id and declared files,
the staged file/CA/anchor bytes, the `config.yaml` `profile:` identity
and environment/jail defaults, and the `BUNDLE.yaml` profile identity —
any disagreement is the integrity class (70). The result and `--json`
document carry the verified profile (`id`, `sha256`, `environment`,
`jail`, `files`, `ca`, `anchors`).

### 4.2 `certificate <dir|archive>`

A package **completion certificate** exactly as produced by `tebako
bundle attest` (spec 48 §2/§3, schema
`docs/spec/schemas/completion-certificate.yaml`): `completion.json`
(schema 1) at the root or inside a single top-level directory of the
archive, the deterministic `COMPLETION.txt` (optional
`COMPLETION.html`), the embedded evidence copies under
`evidence/bundle/`, every per-asset `.sha256` sidecar, and the detached
signature arms under `signatures/`. The same verification rules run in
`tebako completion verify` (spec 48 §3) and here (`certificate`):
`tebako_verify::certificate` is the one implementation.

Verification is strict and fail-closed:

- `completion_certificate_schema` must be 1; `signed` must be true (a
  completion certificate is always signed; 71 otherwise).
- Every recorded check row is validated: a `fail` row is refused
  (`check-failed`), a required row whose status is not `pass` is refused
  (`check-not-passed`) — both the completion class (83).
- Every evidence copy is hashed and size-checked against
  `completion.json` and its `.sha256` sidecar is verified (83 on
  mismatch/missing); the human summary (and optional HTML) and
  `completion.json`'s own sidecar are checked the same way.
- The bundle identity bindings are re-derived from the embedded copies:
  `bundle.manifest_sha256` / `bundle.descriptor_sha256` must equal the
  hashes of the embedded `BUNDLE.files.yaml` / `BUNDLE.yaml`, and when
  `bundle.profile` is recorded its `sha256` must equal the embedded
  `home/profile/profile.yaml`.
- Every declared arm must exist and verify; the required target set is
  `completion.json`, `completion.json.sha256`, `COMPLETION.txt`, its
  sidecar (and `COMPLETION.html` + sidecar when present), every
  evidence copy + sidecar, each carrying a classical arm — and a PQC arm
  too when the certificate records a `pqc_keyid` or the checklist's
  `required_arms` names `pqc` (71 when missing, 72 for an untrusted
  signer).
- The recorded signer identity must be the identity that signed
  `completion.json`: the classical signature's issuer fingerprint must
  equal `signer.arm_fingerprint` (and the PQC arm's its
  `signer.pqc_fingerprint`); the checklist `trust_binding` pins (keyid,
  fingerprint, pqc_keyid, pqc_fingerprint) must match when present.
- Every file in the certificate must be declared (an unexpected file or
  symlink is 83 `unexpected-file`).

Findings are the completion class 83 (`EX_COMPLETION`, the same numeric
code as `EX_TEBAKO_EVIDENCE`), 65 malformed shape, 71 invalid/missing
arm, 72 untrusted signer. The `--json` `result` is the
`completion_verify_schema: 1` document (`checklist_id`, `checks`,
`evidence`, `signer`, `arms[]`, `check_rows[]`).

### 4.3 `compliance <bundle-dir|archive>`

The spec 45 compliance bundle: the full `compliance.json` shape, every
evidence digest/size, the subject identity against the SBOM
`metadata.component` and the sidecars, the provenance statement shape and
subject coverage, the advisory snapshot and the mechanical OpenVEX
derivation from ledger + SBOM, the reproducibility verdict, the allowed
file set, the signed/unsigned discipline and every classical/PQC arm.
Findings are 83 (evidence/compliance class), 71 (signature),
65 (malformed), 64 (usage).

The verb is pack-aware (spec 45 §12.4): a directory or archive carrying
`cra-pack.json` verifies as a CRA technical-documentation pack — the six
Annex VII sections, the Annex I requirement → evidence map, the
declaration identity, the CE-readiness checklist, the Article 14 records
(re-derived from their own timestamps), the embedded compliance bundle
(re-verified through the same bundle rules) and the pack signature arms.
Same exit classes; the `--json` `result` adds a `cra_pack` object (section,
requirement, CE, incident, embedded-bundle and arm counts).

### 4.4 `verdict <file|dir>`

A spec 47 verdict document (or a directory of `*.verdict.json` /
`verdict.json`): strict shape validation, every declared evidence file
hashed beside the verdict, subject digests checked against the subject
file when present and against the evidence block, the per-asset
`.sha256` sidecar when present, and both signature arms
(`<verdict>.asc`, `<verdict>.pqc.asc`) verified against the trust set.
Evidence findings are 83; an untrusted signer is 72; an invalid or
missing claimed arm is 71.

### 4.5 `signature --keyring <file> <artifact> [<asc>...]`

Verify the detached signature(s) over one artifact. Without explicit
`<asc>` arguments the default siblings `<artifact>.asc` (classical) and
`<artifact>.pqc.asc` (PQC) are used when present; naming `<asc>` files
explicitly verifies exactly those (`*.pqc.asc` is the PQC arm). Every
declared arm must verify Trusted (spec 09 §5b's declared-arms rule; no
silent fallback to the other arm). Exit 0 trusted / 71 invalid or
missing / 72 untrusted signer / 74 I/O.

## 5. Exit codes and the `--json` document

| exit | class |
|---|---|
| 0 | verified |
| 64 | usage |
| 65 | malformed descriptor / manifest / verdict / certificate shape |
| 70 | digest or size mismatch (bundle integrity) |
| 71 | signature invalid, untrusted, or missing when claimed |
| 72 | trust anchor failure (unmatched pin, unreadable anchor) |
| 74 | I/O failure |
| 83 | evidence finding (spec 47 §7, `EX_TEBAKO_EVIDENCE`); for `certificate`, the completion class `EX_COMPLETION` (same code: evidence digest/sidecar mismatch, failed check row, trust-binding mismatch, unexpected file) |

`--json` prints ONE schema-versioned document on stdout for success and
failure alike (the exit code is still the named one):

```json
{
  "verify_schema": 1,
  "tool": "tebako-verify",
  "version": "<cli version>",
  "command": "bundle|certificate|compliance|verdict|signature",
  "target": "<path or artifact>",
  "ok": true,
  "exit_code": 0,
  "findings": [{"code": 83, "message": "...", "path": "...", "finding": "evidence-digest-mismatch"}],
  "trust": {"embedded_roots": ["..."], "anchor_keys": ["..."], "pins": ["..."]},
  "result": {}
}
```

`result` is command-specific: the bundle identity + file count + verified
profile block; the certificate document (`completion_verify_schema: 1`);
the compliance summary (evidence,
subjects, components, sidecars, signatures, VEX counts, provenance
source, advisories); the verdict array (`verified`, `verdicts`); the
signature report (`artifact`, `artifact_sha256`, `state`, `arms[]`
carrying arm, file, state, keyid, primary keyid, fingerprint,
algorithm).

## 6. Size gate and release wiring

- Built in its own cargo invocation (`cargo build --release -p
  tebako-verify`) on every release platform and in CI; the leg scripts
  stage/strip it beside the bootstrap and `stage.sh` enforces the < 3 MiB
  gate (the same `BOOTSTRAP_SIZE_BUDGET` = 3145728) on every platform.
- Released as `tebako-verify-<version>-<platform>[.exe]` beside the other
  tools; the release signing pass signs it and its `.sha256` sidecar like
  every asset (classical `.asc` + PQC `.pqc.asc` arms when armed); a
  CycloneDX SBOM is staged for it (one per non-installer part).
- CI runs the crate's tests and `ci/verify-standalone-e2e.sh`, the
  bare-binary acceptance: a good bundle/archive, compliance bundle,
  verdict, certificate and signature pass with `TEBAKO_HOME` unset and
  no network; every tampered or missing input fails by its named code.
