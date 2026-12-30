# 48 — The standalone offline verifier: `tebako-verify`

**Status: SHIPPED** (`crates/tebako-verify`, bin `tebako-verify`). Owner:
`crates/tebako-verify` (library + binary); the verification rules are
shared with `tebako-cli` through the same crate (spec 14: no duplicated
verification rules). The embedded root constants are owned by
`crates/tebako-roots` (zero-dependency), re-exported by `tebako-signer`.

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
tebako-verify signature --keyring <file> <artifact> [<asc>...]
                       [--anchors <file|dir>] [--json]
tebako-verify --version | --help
```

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

## 3. The pure-Rust OpenPGP verification engine

The shipped bootstrap cannot link librnp/Botan and stay under the gate
(that chain is why `tebako-pkg` is ~15 MB). `tebako-verify` therefore
verifies OpenPGP signatures with a pure-Rust engine
(`tebako_verify::openpgp`, `ring` for Ed25519 + SHA-1/256/384/512,
`fips204` for ML-DSA-65 — no new crypto family enters the build):

- ASCII armor (radix-64 + CRC-24) and old/new-format packet framing;
- v4 and v6 public key packets, fingerprints and key IDs (RFC 9580
  §5.5.4: v4 SHA-1 / low 64-bit keyid, v6 SHA-256 / high 64-bit keyid);
- v4 and v6 signature packets (binary document `0x00`, subkey binding
  `0x18` with embedded primary-key binding `0x19`, the v6 salt);
- the signature hash of RFC 9580 §5.2.4 (salt first for v6, the
  key-prefix hash for key-bound signatures, the `version || 0xFF ||
  length` trailer);
- signing algorithms: **22 EdDSALegacy** (Ed25519Legacy — the type both
  embedded roots carry), **27 Ed25519**, and **30 ML-DSA-65+Ed25519**
  (RFC 9980 §5.2: a 32-octet Ed25519 key + 1952-octet ML-DSA-65 key, a
  64 + 3309-octet signature, both arms MUST verify over the OpenPGP
  digest; hash ≥ 256 bits);
- hash algorithms: SHA-1 (legacy), SHA-256, SHA-384, SHA-512; any other
  is the named `unsupported` refusal, never reported as "invalid";
- a subkey signs only through a valid binding signature by its primary
  (the embedded `0x19` back-signature is verified when present);
- classification: **Trusted** (valid and the issuer key/parent is in the
  trust set) / **Untrusted** (well-formed, issuer not in the trust set)
  / **Invalid** (does not verify or the subkey binding is invalid).

Parity with librnp is proven by `crates/tebako-verify/tests/
openpgp_parity.rs`: rnp-rs mints v4 keys, v4 subkeyed keys and a v6
dual-mode key (classical + RFC 9980 composite), signs with every arm,
and the pure-Rust engine verifies them — including tamper detection and
the composite both-arms-must-verify rule. The rnp dependency is
dev-only and POSIX-only (like the bootstrap's chain tests); the shipped
binary carries no librnp.

The `tebako-verify` library crate is the ONE owner of the bundle,
compliance, verdict and certificate verification rules. `tebako-cli`
links the same crate and supplies the librnp engine
(`tebako_cli::rnp_verify`) and the store keyring, so the CLI and the
standalone binary can never drift.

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

### 4.2 `certificate <dir|archive>`

A package **completion certificate**: `completion.json` at the root (or
inside a single top-level directory of the archive) plus its evidence
files and signature arms.

`completion.json` key set (additive-only):

| key | type | meaning |
|---|---|---|
| `completion_certificate_schema` | int | `1` forever; anything else is refused (65) |
| `generated_at` | string | RFC 3339 creation stamp |
| `generator` | `{name, version}` | the producing tool |
| `bundle` | `{payload, version, platform, sha256?}` | the attested bundle identity |
| `checklist` | `{id, sha256}` | the checklist that was run (sha256 64-hex) |
| `verdict` | `"pass"` | the aggregate verdict; anything else is refused (65) |
| `checks` | `[{id, status, detail}]` | every checklist item; every status MUST be `pass` (a failed check is 65, finding `check-failed`) |
| `evidence` | `[{path, sha256, size?, role?}]` | files carried in the certificate; each is hashed and size-checked (83 on mismatch/missing) |
| `signed` | bool | whether signature arms were emitted |
| `signer` | `{keyid, pqc_keyid?}` or null | the signer identity (16-hex keyids) |
| `arms` | `[{arm, covers, path, keyid}]` | the declared arms (`classical` / `pqc`); `covers` names `completion.json`, an evidence file, or a sidecar |
| `sidecars` | `[{path, artifact, sha256}]` (optional) | per-asset `.sha256` sidecars over evidence files |

Verification is strict and fail-closed: every file in the certificate is
accounted for (an unexpected file or symlink is 83); every declared arm
must exist and verify; `signed: true` requires the classical arm over
`completion.json`, every evidence file and every sidecar (and the PQC
arm too when `signer.pqc_keyid` is recorded); `signed: false` requires
no `.asc` file, no signer and no arms (else 71). An unsigned
certificate is accepted loudly, and refused (71) under
`TEBAKO_REQUIRE_SIGNED=1`.

### 4.3 `compliance <bundle-dir|archive>`

The spec 45 compliance bundle: the full `compliance.json` shape, every
evidence digest/size, the subject identity against the SBOM
`metadata.component` and the sidecars, the provenance statement shape and
subject coverage, the advisory snapshot and the mechanical OpenVEX
derivation from ledger + SBOM, the reproducibility verdict, the allowed
file set, the signed/unsigned discipline and every classical/PQC arm.
Findings are 83 (evidence/compliance class), 71 (signature),
65 (malformed), 64 (usage).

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
| 83 | evidence finding (spec 47 §7, `EX_TEBAKO_EVIDENCE`) |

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

`result` is command-specific: the bundle identity + file count; the
certificate summary (bundle identity, checklist, checks, evidence count,
arms verified, signer keyids); the compliance summary (evidence,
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
