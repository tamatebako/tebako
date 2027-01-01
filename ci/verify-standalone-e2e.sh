#!/bin/bash
# verify-standalone-e2e.sh — the bare-binary offline acceptance proof for
# `tebako-verify` (the standalone receiving-side verifier).
#
#   TEBAKO_VERIFY_BIN=target/release/tebako-verify ci/verify-standalone-e2e.sh
#
# Every check runs the SHIPPED binary alone — no tebako CLI, no cargo, no
# network, no `TEBAKO_HOME` (the variable is removed and pointed at a
# nonexistent directory so a store lookup would fail loudly):
#
#   1. a good bundle directory and its tar.gz archive PASS (exit 0, JSON
#      `verify_schema: 1`, ok true);
#   2. a tampered bundle file and an extra unlisted file FAIL named (70);
#   3. a good compliance bundle PASSES; a tampered SBOM FAILS (83);
#   4. a good unsigned verdict PASSES; a tampered evidence file FAILS (83);
#   5. the committed real-shaped completion certificate PASSES against
#      its anchor key; a tampered evidence copy FAILS (83), a tampered
#      signature arm FAILS (71), a missing arm FAILS (71) and the
#      certificate without its anchor FAILS untrusted (72);
#   6. a good detached signature verifies against its keyring (0); a
#      tampered artifact FAILS (71); a foreign keyring FAILS untrusted
#      (72); a missing signature FAILS (71); an unknown anchor pin FAILS
#      (72).
#
# The unsigned fixtures are tiny and computed with coreutils/shasum (no
# gpg, no openssl, no python); the signed ones are committed under
# crates/tebako-verify/tests/fixtures/ (sign/ — the gpg-minted detached
# signature fixture and its public key; completion/ — a completion
# certificate signed by that same key).
#
# POSIX bash; no shell-outs from the binary itself — this script is the
# harness, not the product.
set -euo pipefail

REPO_ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
BIN="${TEBAKO_VERIFY_BIN:-$REPO_ROOT/target/release/tebako-verify}"
if [ ! -x "$BIN" ]; then
  echo "verify-standalone-e2e: missing tebako-verify binary at $BIN (set TEBAKO_VERIFY_BIN or build it: cargo build --release -p tebako-verify)" >&2
  exit 64
fi

WORK=$(mktemp -d "${TMPDIR:-/tmp}/tebako-verify-e2e.XXXXXX")
trap 'rm -rf "$WORK"' EXIT

# The bare binary runs with NO store and no network configuration.
unset TEBAKO_HOME TEBAKO_REQUIRE_SIGNED TEBAKO_OFFLINE || true
export TEBAKO_HOME="$WORK/no-such-tebako-home"

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d' ' -f1
  else
    echo "verify-standalone-e2e: no sha256 tool (sha256sum/shasum)" >&2
    exit 64
  fi
}

failures=0
pass() { echo "ok   $*"; }
fail() { echo "FAIL $*" >&2; failures=$((failures + 1)); }

# expect <expected-exit> <label> -- <tebako-verify args...>
expect() {
  expected=$1
  label=$2
  shift 3
  set +e
  out=$("$BIN" "$@" 2>&1)
  rc=$?
  set -e
  if [ "$rc" -eq "$expected" ]; then
    pass "$label (exit $rc)"
  else
    fail "$label: expected exit $expected, got $rc"
    printf '%s\n' "$out" | sed 's/^/       /' >&2
  fi
  LAST_OUT=$out
}

expect_json_ok() {
  label=$1
  shift
  set +e
  out=$("$BIN" "$@" --json 2>&1)
  rc=$?
  set -e
  if [ "$rc" -ne 0 ]; then
    fail "$label: expected exit 0, got $rc"
    printf '%s\n' "$out" | sed 's/^/       /' >&2
    return
  fi
  if printf '%s' "$out" | grep -Eq '"verify_schema": *1' \
    && printf '%s' "$out" | grep -Eq '"ok": *true'; then
    pass "$label (JSON verify_schema 1, ok true)"
  else
    fail "$label: JSON document lacks verify_schema 1 / ok true"
    printf '%s\n' "$out" | sed 's/^/       /' >&2
  fi
}

# ---------------------------------------------------------------------
# 1 + 2. bundle
# ---------------------------------------------------------------------
BUNDLE="$WORK/bundle"
mkdir -p "$BUNDLE/bin"
cat > "$BUNDLE/BUNDLE.yaml" <<'EOF'
schema_version: 1
payload: probe
version: 1.0.0
platform: linux-gnu-x86_64
tebako: 2.8.112
manifest: BUNDLE.files.yaml
commands:
  - probe
EOF
printf '#!/bin/sh\nprintf probe\n' > "$BUNDLE/bin/probe"

write_bundle_manifest() {
  root=$1
  {
    echo "schema_version: 1"
    echo "files:"
    ( cd "$root" && find . -type f ! -name BUNDLE.files.yaml | sed 's|^\./||' | LC_ALL=C sort ) |
      while IFS= read -r rel; do
        echo "  - path: $rel"
        echo "    sha256: $(sha256_of "$root/$rel")"
        echo "    size: $(wc -c < "$root/$rel" | tr -d ' ')"
      done
  } > "$root/BUNDLE.files.yaml"
}
write_bundle_manifest "$BUNDLE"

expect_json_ok "bundle directory passes" bundle "$BUNDLE"
expect 0 "bundle human output" -- bundle "$BUNDLE"

# archive (top-level directory inside the tarball)
( cd "$WORK" && tar -czf bundle.tar.gz bundle )
expect_json_ok "bundle archive passes" bundle "$WORK/bundle.tar.gz"

printf '#!/bin/sh\nprintf hacked\n' > "$BUNDLE/bin/probe"
LAST_OUT=""
expect 70 "tampered bundle file fails (70)" -- bundle "$BUNDLE"
case "$LAST_OUT" in *bin/probe*) pass "tamper finding names the file" ;; *) fail "tamper finding does not name bin/probe" ;; esac
printf '#!/bin/sh\nprintf probe\n' > "$BUNDLE/bin/probe"
printf 'surprise' > "$BUNDLE/bin/extra"
expect 70 "unexpected file fails (70)" -- bundle "$BUNDLE"
rm -f "$BUNDLE/bin/extra"

# ---------------------------------------------------------------------
# 3. compliance bundle
# ---------------------------------------------------------------------
COMP="$WORK/compliance"
mkdir -p "$COMP/advisories" "$COMP/signatures"
SUBJECT_SHA=$(printf 'ab%.0s' $(seq 1 32))
cat > "$COMP/sbom.cdx.json" <<EOF
{"bomFormat":"CycloneDX","specVersion":"1.6","metadata":{"component":{"type":"application","name":"probe","version":"1.0.0","purl":"pkg:generic/probe@1.0.0","hashes":[{"alg":"SHA-256","content":"$SUBJECT_SHA"}]}},"components":[{"name":"rack","version":"3.1.0","purl":"pkg:gem/rack@3.1.0"}]}
EOF
cat > "$COMP/provenance.intoto.json" <<EOF
{"_type":"https://in-toto.io/Statement/v1","predicateType":"https://slsa.dev/provenance/v1.1","subject":[{"name":"probe-1.0.0.tfs","digest":{"sha256":"$SUBJECT_SHA"}}],"predicate":{"buildDefinition":{"buildType":"https://tebako.org/build/v1","externalParameters":{}},"runDetails":{"builder":{"id":"https://tebako.org/builder/tebako-publish/v1"}}}}
EOF
printf 'schema_version: 1\nentries: []\n' > "$COMP/advisories/advisory-ledger.yaml"
cat > "$COMP/vex.json" <<'EOF'
{"@context":"https://openvex.dev/ns/v0.2.0","@id":"https://example.invalid/vex/probe","author":"verify e2e","timestamp":"2026-12-30T00:00:00Z","tooling":"tebako-verify e2e","version":1,"statements":[]}
EOF
printf 'compliance bundle fixture\n' > "$COMP/README.txt"
printf '%s  probe-1.0.0.tfs\n' "$SUBJECT_SHA" > "$COMP/signatures/probe-1.0.0.tfs.sha256"

evidence_row() { # <path> <role> [<source>]
  path=$1 role=$2 source=${3:-}
  bytes=$(wc -c < "$COMP/$path" | tr -d ' ')
  sha=$(sha256_of "$COMP/$path")
  if [ -n "$source" ]; then
    printf '{"path":"%s","role":"%s","sha256":"%s","size":%s,"source":"%s"}' "$path" "$role" "$sha" "$bytes" "$source"
  else
    printf '{"path":"%s","role":"%s","sha256":"%s","size":%s}' "$path" "$role" "$sha" "$bytes"
  fi
}
cat > "$COMP/compliance.json" <<EOF
{"compliance_bundle_schema":1,"generated_at":"2026-12-30T00:00:00Z","generator":{"name":"tebako","version":"2.8.112"},"signed":false,"signer":null,"provenance_source":"synthesized","reproducibility":{"included":false,"note":"not included"},"vex_summary":{"statements":0,"affected":0,"not_affected":0,"under_investigation":0},"subjects":[{"role":"payload","name":"probe","version":"1.0.0","purl":"pkg:generic/probe@1.0.0","sha256":"$SUBJECT_SHA","file":"probe-1.0.0.tfs","sbom":"sbom.cdx.json","sidecar":"signatures/probe-1.0.0.tfs.sha256"}],"evidence":[$(evidence_row sbom.cdx.json sbom),$(evidence_row provenance.intoto.json provenance synthesized),$(evidence_row advisories/advisory-ledger.yaml advisories empty),$(evidence_row vex.json vex),$(evidence_row README.txt readme)],"signatures":{"arms":[],"sidecars":[{"path":"signatures/probe-1.0.0.tfs.sha256","artifact":"probe-1.0.0.tfs","sha256":"$SUBJECT_SHA"}]}}
EOF

expect_json_ok "compliance bundle passes" compliance "$COMP"
printf '\n' >> "$COMP/sbom.cdx.json"
LAST_OUT=""
expect 83 "tampered compliance evidence fails (83)" -- compliance "$COMP"
case "$LAST_OUT" in *sbom.cdx.json*) pass "compliance finding names sbom.cdx.json" ;; *) fail "compliance finding does not name sbom.cdx.json" ;; esac

# ---------------------------------------------------------------------
# 4. verdict
# ---------------------------------------------------------------------
VERDICT="$WORK/verdict"
mkdir -p "$VERDICT"
printf 'evidence bytes\n' > "$VERDICT/repro.json"
REPRO_SHA=$(sha256_of "$VERDICT/repro.json")
cat > "$VERDICT/repro.verdict.json" <<EOF
{"schema_version":1,"kind":"reproducibility","id":"repro-1","created_at":"2026-12-30T00:00:00Z","subject":[{"kind":"tag","ref":"v2.8.112","commit":"1212121212121212121212121212121212121212"}],"inputs":{"runner":"e2e","toolchain":"rust","os":"linux","triplet":"x86_64-linux","tebako_version":"2.8.112","source_commit":"1212121212121212121212121212121212121212"},"result":{"status":"pass","checks":[{"name":"reproducible-press","status":"pass","detail":"deterministic"}]},"evidence":[{"name":"repro.json","sha256":"$REPRO_SHA"}],"signature":{"signed":false}}
EOF
expect_json_ok "unsigned verdict passes" verdict "$VERDICT"
printf 'tampered\n' > "$VERDICT/repro.json"
expect 83 "tampered verdict evidence fails (83)" -- verdict "$VERDICT"

# ---------------------------------------------------------------------
# 4b. reproduce (spec 52): the verdict's reproducibility block, the
#     rebuilt artifact compared against its pin, the first differing byte
# ---------------------------------------------------------------------
REPRO="$WORK/reproduce"
mkdir -p "$REPRO/published" "$REPRO/artifacts"
printf 'repro-app-image-bytes\n' > "$REPRO/published/repro-app.tfs"
ART_SHA=$(sha256_of "$REPRO/published/repro-app.tfs")
ART_SIZE=$(wc -c < "$REPRO/published/repro-app.tfs" | tr -d ' ')
cat > "$REPRO/published/repro-block.verdict.json" <<EOF
{"schema_version":1,"kind":"reproducibility","id":"repro-block-1","created_at":"2026-12-30T00:00:00Z","subject":[{"kind":"artifact","ref":"repro-app.tfs","sha256":"$ART_SHA"}],"inputs":{"runner":"e2e","toolchain":"tfs 2.8.112","os":"linux","triplet":"universal","tebako_version":"2.8.112","source_commit":"1212121212121212121212121212121212121212"},"result":{"status":"pass","checks":[{"name":"cross-host-image-identity","status":"pass","detail":"both legs imaged byte-identically"}]},"evidence":[],"signature":{"signed":false},"reproducibility":{"source_date_epoch":"1700000000","toolchain":[{"name":"tfs","version":"2.8.112"}],"rebuild":{"kind":"limnifs-image","tree":"ci/fixtures/repro-payload"},"artifacts":[{"name":"repro-app.tfs","sha256":"$ART_SHA","size":$ART_SIZE}]}}
EOF
cat > "$REPRO/published/noblock.verdict.json" <<EOF
{"schema_version":1,"kind":"reproducibility","id":"repro-noblock-1","created_at":"2026-12-30T00:00:00Z","subject":[{"kind":"tag","ref":"v2.8.112","commit":"1212121212121212121212121212121212121212"}],"inputs":{"runner":"e2e","toolchain":"tfs 2.8.112","os":"linux","triplet":"universal","tebako_version":"2.8.112","source_commit":"1212121212121212121212121212121212121212"},"result":{"status":"pass","checks":[{"name":"reproducible-press","status":"pass","detail":"deterministic"}]},"evidence":[],"signature":{"signed":false}}
EOF
cp "$REPRO/published/repro-app.tfs" "$REPRO/artifacts/repro-app.tfs"
expect 0 "reproduce: a rebuilt artifact matching its pin passes" -- reproduce "$REPRO/published/repro-block.verdict.json" --artifacts "$REPRO/artifacts"
expect_json_ok "reproduce: JSON report passes" reproduce "$REPRO/published/repro-block.verdict.json" --artifacts "$REPRO/artifacts"
set +e
REPRO_JSON=$("$BIN" reproduce "$REPRO/published/repro-block.verdict.json" --artifacts "$REPRO/artifacts" --json 2>&1)
set -e
case "$REPRO_JSON" in *'"reproducibility_report_schema": 1'*'"status": "match"'*) pass "reproduce: report carries the schema and the match row" ;; *) fail "reproduce: report lacks the schema or the artifact row" ;; esac
# one byte differs (offset 10): the human diff names the artifact and the offset
printf 'repro-app-Image-bytes\n' > "$REPRO/artifacts/repro-app.tfs"
LAST_OUT=""
expect 83 "reproduce: a differing rebuilt artifact fails (83)" -- reproduce "$REPRO/published/repro-block.verdict.json" --artifacts "$REPRO/artifacts"
case "$LAST_OUT" in *"repro-app.tfs  MISMATCH"*"first differing byte at offset 10"*) pass "reproduce: the diff names the artifact and the first differing byte" ;; *) fail "reproduce: the diff does not name the artifact and the first differing byte" ;; esac
expect 74 "reproduce: a missing rebuilt artifact fails (74)" -- reproduce "$REPRO/published/repro-block.verdict.json" --artifacts "$WORK/no-such-artifacts"
expect 65 "reproduce: a verdict without the block fails (65)" -- reproduce "$REPRO/published/noblock.verdict.json" --artifacts "$REPRO/artifacts"
expect 64 "reproduce: no --artifacts is a usage error (64)" -- reproduce "$REPRO/published/repro-block.verdict.json"

# ---------------------------------------------------------------------
# 5. completion certificate (committed real certificate, gpg-signed by
#    the fixture key whose public half is tests/fixtures/sign/public.asc)
# ---------------------------------------------------------------------
CERTFIX="$REPO_ROOT/crates/tebako-verify/tests/fixtures/completion"
CERT_KEY="$REPO_ROOT/crates/tebako-verify/tests/fixtures/sign/public.asc"
CERT="$WORK/certificate"
cp -R "$CERTFIX" "$CERT"
expect_json_ok "certificate passes" certificate "$CERT" --anchors "$CERT_KEY"
printf 'x' >> "$CERT/evidence/bundle/BUNDLE.yaml"
LAST_OUT=""
expect 83 "tampered certificate evidence fails (83)" -- certificate "$CERT" --anchors "$CERT_KEY"
case "$LAST_OUT" in *evidence-digest-mismatch*|*evidence-mismatch*) pass "certificate finding names the evidence digest" ;; *) fail "certificate finding unnamed" ;; esac
cp "$CERTFIX/evidence/bundle/BUNDLE.yaml" "$CERT/evidence/bundle/BUNDLE.yaml"
sed -i.bak '/^-----END PGP SIGNATURE-----/i\
AAAA
' "$CERT/signatures/completion.json.asc" && rm -f "$CERT/signatures/completion.json.asc.bak"
expect 71 "tampered certificate signature fails (71)" -- certificate "$CERT" --anchors "$CERT_KEY"
cp "$CERTFIX/signatures/completion.json.asc" "$CERT/signatures/completion.json.asc"
rm -f "$CERT/signatures/completion.json.sha256.asc"
LAST_OUT=""
expect 71 "certificate with a missing arm fails (71)" -- certificate "$CERT" --anchors "$CERT_KEY"
case "$LAST_OUT" in *signature-arm-missing*) pass "missing-arm finding named" ;; *) fail "missing-arm finding unnamed" ;; esac
cp "$CERTFIX/signatures/completion.json.sha256.asc" "$CERT/signatures/completion.json.sha256.asc"
expect 72 "certificate without its anchor fails untrusted (72)" -- certificate "$CERT"

# ---------------------------------------------------------------------
# 6. detached signatures (committed fixture: public.asc + hello.txt.asc)
# ---------------------------------------------------------------------
SIGFIX="$REPO_ROOT/crates/tebako-verify/tests/fixtures/sign"
cp "$SIGFIX/hello.txt" "$WORK/hello.txt"
cp "$SIGFIX/hello.txt.asc" "$WORK/hello.txt.asc"
LAST_OUT=""
set +e
LAST_OUT=$("$BIN" signature --keyring "$SIGFIX/public.asc" "$WORK/hello.txt" --json 2>&1)
rc=$?
set -e
if [ "$rc" -eq 0 ]; then pass "detached signature verifies (exit 0)"; else fail "detached signature: expected 0, got $rc"; printf '%s\n' "$LAST_OUT" >&2; fi
if printf '%s' "$LAST_OUT" | grep -Eq '"state": *"trusted"'; then pass "signature JSON state trusted"; else fail "signature JSON state is not trusted"; fi

printf 'tampered\n' >> "$WORK/hello.txt"
expect 71 "tampered artifact fails (71)" -- signature --keyring "$SIGFIX/public.asc" "$WORK/hello.txt"
cp "$SIGFIX/hello.txt" "$WORK/hello.txt"

expect 72 "foreign keyring is untrusted (72)" -- signature --keyring "$SIGFIX/other.asc" "$WORK/hello.txt"

mkdir -p "$WORK/unsigned"
cp "$SIGFIX/hello.txt" "$WORK/unsigned/hello.txt"
LAST_OUT=""
expect 71 "missing signature fails (71)" -- signature --keyring "$SIGFIX/public.asc" "$WORK/unsigned/hello.txt"
case "$LAST_OUT" in *signature-missing*) pass "missing-signature finding named" ;; *) fail "missing-signature finding unnamed" ;; esac

# An anchor pin that matches no loaded key fails closed (72).
printf '%s\n' "0000000000000000000000000000000000000000" > "$WORK/bad-pin.txt"
expect 72 "unknown anchor pin fails (72)" -- signature --keyring "$SIGFIX/public.asc" "$WORK/hello.txt" --anchors "$WORK/bad-pin.txt"

# ---------------------------------------------------------------------
# --version / --help stay clean (the release ship-gate's bare-launch smoke)
# ---------------------------------------------------------------------
expect 0 "--version exits 0" -- --version
expect 0 "--help exits 0" -- --help

if [ "$failures" -ne 0 ]; then
  echo "verify-standalone-e2e: $failures check(s) FAILED" >&2
  exit 1
fi
echo "verify-standalone-e2e: all checks passed (bare binary, TEBAKO_HOME=$TEBAKO_HOME, no network)"
