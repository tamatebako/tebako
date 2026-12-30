# Verify on the receiving side

You received a tebako delivery — a bundle, a package completion
certificate, a compliance bundle, a signed verification verdict, or a
bare artifact with detached signatures — and you must verify it on a
machine that has **no tebako installation, no package manager, no
network and no store**. `tebako-verify` is the small binary that does
exactly that.

It reads only the files you hand it, the embedded first-party trust
roots and the out-of-band anchors you supply. It never reads
`TEBAKO_HOME`, never opens a socket, and never spawns a process. The
normative contract is spec 49 (`docs/spec/49-standalone-verifier.md`); the package completion
certificate it verifies is specified in spec 48 (`docs/spec/48-airgap-profiles-and-completion.md`).

## Get the binary and check it

`tebako-verify` is released for every platform beside the other tools:

```
tebako-verify-<version>-<platform>[.exe]
tebako-verify-<version>-<platform>.sha256
tebako-verify-<version>-<platform>.asc        (classical signature)
tebako-verify-<version>-<platform>.pqc.asc    (PQC signature, when armed)
```

Copy the binary, its `.sha256` sidecar and the signature files across
the air gap. Check the digest, then verify the signature against the
publisher's public key (the embedded first-party roots are always
trusted; your own key or a pinned fingerprint goes in `--anchors`):

```sh
# 1. the sidecar anchors the bytes
sha256sum -c tebako-verify-<version>-<platform>.sha256
# 2. the detached signature verifies against the trusted key set
tebako-verify signature \
  --keyring publisher.asc \
  tebako-verify-<version>-<platform>
```

A good signature exits `0` and reports the key id and algorithm
(`EdDSALegacy`, `Ed25519`, or the RFC 9980 composite
`ML-DSA-65+Ed25519`). A tampered binary exits `71`, a signer outside
your keyring exits `72`.

## Verify what was delivered

Pick the subcommand that matches the delivery:

```sh
tebako-verify bundle      <bundle-dir | bundle.tar.gz>   --anchors anchors/
tebako-verify certificate <cert-dir | cert.tar.gz>       --anchors anchors/
tebako-verify compliance  <bundle-dir | bundle.tar.gz>   --anchors anchors/
tebako-verify verdict     <verdict.json | verdict-dir>   --anchors anchors/
tebako-verify signature --keyring publisher.asc <artifact> [<artifact>.asc ...]
```

Add `--json` for one schema-versioned machine document
(`verify_schema: 1`) on stdout — it is printed for both success and
failure, so a script can branch on `ok` / `findings[].finding` and still
check the exit code.

What each one checks:

| subcommand | what passes | what fails (named exit) |
|---|---|---|
| `bundle` | `BUNDLE.yaml` + `BUNDLE.files.yaml`: every file hashed, size matched, symlink targets matched, no missing / extra file, every payload image and runtime artifact re-checked against its `.sha256` marker | tampered or missing file (70), malformed descriptor/manifest (65), unsafe archive entry |
| `certificate` | the package completion certificate (spec 48 §2/§3): `completion.json` shape, every check row `pass`, every evidence copy + `.sha256` sidecar, the human summary, the bundle identity bindings (manifest/descriptor/profile hashes), every classical/PQC arm over `completion.json` + `COMPLETION.txt` + evidence + sidecars, the signer identity and checklist trust-binding pins | tampered/missing evidence, sidecar or unexpected file, a failed/not-passed check, a trust-binding mismatch (83), malformed shape (65), missing/invalid signature arm (71), signer not in the key set (72) |
| `compliance` | `compliance.json` shape, evidence digests, subject identity vs SBOM, sidecars, provenance coverage, advisory ledger + mechanical OpenVEX derivation, reproducibility verdict, every signature arm | tampered evidence / VEX inconsistency (83), signature invalid / untrusted when claimed (71), malformed (65) |
| `verdict` | verdict shape, declared evidence digests beside the verdict, subject digests, per-asset `.sha256` sidecar, both arms (`<verdict>.asc`, `<verdict>.pqc.asc`) | evidence missing/tampered (83), untrusted signer (72), invalid or missing claimed arm (71) |
| `signature` | every declared arm over the artifact (default `<artifact>.asc` and `<artifact>.pqc.asc`, or explicit `<asc>` paths); both arms must verify | invalid signature (71), no signature (71), signer not in the key set (72) |

## Trust anchors on an air-gapped host

The trust set is always: the **embedded first-party roots** (the
current v6 dual-mode anchor and its predecessor — compiled in, no files
needed) **plus** whatever you supply:

- `--anchors <file>`: an armored PGP public key block (or several), or
  a list of pinned fingerprints (40-hex v4 / 64-hex v6, one per line);
- `--anchors <dir>`: every file in the directory (sorted), each an
  armored key block or a fingerprint list — the pin-store layout
  `<FINGERPRINT>.pub` works as-is;
- `--keyring <file>` (for `signature`): the trusted public key file.

A pinned fingerprint must match a key in the loaded set. A typo or a
foreign pin fails closed with exit `72` and the finding
`... matches no embedded root or anchor key` — it is never a silent
no-op. Pins guard against shipping the wrong key set; they never remove
trust from the embedded roots.

A completion certificate is always signed; an unsigned `completion.json` fails closed (71).

Example: anchor the publisher's key for a compliance bundle:

```sh
tebako-verify compliance bundle.tar.gz \
  --anchors publisher.asc \
  --anchors publisher.fingerprint
```

## Exit codes

| exit | meaning |
|---|---|
| `0` | verified |
| `64` | usage |
| `65` | malformed manifest / descriptor / verdict / certificate |
| `70` | digest or size mismatch (bundle integrity) |
| `71` | signature invalid, or missing when claimed |
| `72` | trust anchor failure (unmatched pin, unreadable anchor key material) |
| `74` | I/O failure |
| `83` | evidence finding (missing or mismatched evidence, sidecar, unexpected file) |

## What the verifier will not do

- It does not read a store: `TEBAKO_HOME` is irrelevant (point it
  anywhere, or leave it unset). Only the embedded roots and your
  `--anchors` / `--keyring` inputs are trusted.
- It makes no network call and links no HTTP stack.
- It runs no subprocess (no `tar`, no `gpg`, no `openssl`): archive
  extraction and OpenPGP verification are in-process Rust.
- It does not accept a `verdict`, `certificate` or `signature` failure
  as a warning: each failure is a named exit code and a named finding.
  An **unsigned** compliance bundle or verdict is accepted as first-class
  (with a loud note) unless `TEBAKO_REQUIRE_SIGNED=1` is set, in which
  case it fails closed with 71. A completion certificate is always
  signed: an unsigned `completion.json` is refused (71).

## A scripted receipt

```sh
export TEBAKO_HOME=/nonexistent          # prove no store is consulted
tebako-verify bundle      delivery/bundle.tar.gz      --json > bundle-receipt.json || exit 1
tebako-verify certificate delivery/certificate.tar.gz --json > certificate-receipt.json || exit 1
tebako-verify compliance  delivery/compliance.tar.gz  --json > compliance-receipt.json || exit 1
```

On a good delivery every exit is `0`, `ok` is `true`, and `findings` is
empty; any tamper or missing piece flips `ok` to `false` with the named
code in `exit_code` and `findings`.
