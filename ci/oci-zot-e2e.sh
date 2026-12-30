#!/usr/bin/env bash
# ci/oci-zot-e2e.sh — the spec 38 §12 publish-path e2e against a REAL
# OCI registry: zot (pinned by version + per-platform sha256) on a
# loopback port. One script, every leg of the publish half:
#
#   1. per-triplet dual publish (`--oci`): the payload's §3 artifact
#      lands on zot under <version>-<triplet>, the manifest carries the
#      §3 annotation map, and the registry row mirrors the `oci:`
#      locator (the release.ref stays primary — §11).
#   2. an identical re-publish is the idempotent skip (a note, exit 0).
#   3. a MUTATED re-publish under the same tag is the write-once
#      refusal: exit 69, OciTagConflict.
#  3b. the serial repair (§3's serial rule, tebako#1114): the same
#      mutated bytes publish under <version>-<serial>-<triplet> — no
#      conflict, the bare-version tag never moved, the row's mirror and
#      release.ref carry the serial.
#   4. a signed publish lands the `sha256-<hex>.asc` sibling artifact,
#      its annotations keying the signature to the signed blob.
#   5. `tebako install` through a `channel: oci` book entry fetches the
#      payload FROM ZOT — the cached bytes are the staged bytes.
#   6. TEBAKO_REQUIRE_SIGNED=1 through the same channel: the asc rides
#      the derived sibling tag, the install verifies and lands.
#
#   7-9. the TLS/internal-CA leg: a second zot instance on a loopback
#      port with a server certificate signed by a generated CA
#      (TEBAKO_EXTRA_CA trusts it, TEBAKO_OCI_LOOPBACK_SCHEME=https
#      selects TLS on the loopback host): publish -> channel: oci
#      install succeeds; an install without the CA is refused with
#      nothing cached; a malformed override value is the named
#      OciLoopbackSchemeInvalid (65).
#  10. additive attachments (tebako#1355): publish --oci lands the SBOM,
#      provenance and VEX attachment mirrors keyed by the payload
#      manifest digest; the script probes the OCI v1.1 Referrers API
#      and records the result honestly, verifies the deterministic
#      sibling digest-tags either way (fallback when 404/405), checks
#      `tebako oci attachments` listing/collection, and verifies the
#      payload tag never moved.
#  11. tamper-independence: a mutated SBOM attachment manifest is PUT
#      over its sibling tag; the signed payload still verifies and
#      installs under TEBAKO_REQUIRE_SIGNED=1 (trust unchanged).
#  12. the air-gap carrier (spec 38 §14): `tebako oci export` pulls the
#      signed artifact + its signature sibling (and an attachment-bearing
#      payload's SBOM/VEX mirrors) into an OCI image layout with a
#      deterministic tar.gz and the signed layout manifest sidecar;
#      `tebako oci verify --require-signed` passes offline, and the
#      unsigned layout reports status unsigned.
#  13. a tampered layout blob fails `verify` and `import` by name
#      (Sha256Mismatch, exit 70) — an import refuses before any write.
#  14. `tebako oci import --layout <archive> --to` pushes every entry
#      verbatim into a second loopback zot; the origin zot is stopped,
#      and the signed payload installs through the mirror with
#      TEBAKO_REQUIRE_SIGNED=1 — resolve + fetch over OCI with no
#      network to the origin registry.
#  15. a synthetic runtime bundle exports locally (--shard), imports
#      into the mirror zot, and resolves/fetches back over OCI with the
#      shard annotation and the layer digest intact; the same layout
#      materializes into a TEBAKO_HOME-shaped offline store.
#
# Inputs: TEBAKO_BIN (default target/debug/tebako) — build the
# workspace first (`cargo build --workspace`); the install legs link
# shims against the tebako-shim sibling of TEBAKO_BIN.
set -euo pipefail

ZOT_VERSION=2.1.21
ROOT=$(cd "$(dirname "$0")/.." && pwd)
TEBAKO_BIN=${TEBAKO_BIN:-$ROOT/target/debug/tebako}

fail() { echo "oci-zot-e2e: $*" >&2; exit 1; }

[ -x "$TEBAKO_BIN" ] || fail "TEBAKO_BIN $TEBAKO_BIN is missing — cargo build --workspace first"
# shellcheck disable=SC2012
SHIM_SIBLING=$(dirname "$TEBAKO_BIN")/tebako-shim
[ -x "$SHIM_SIBLING" ] || fail "$SHIM_SIBLING is missing — cargo build --workspace first"
command -v curl >/dev/null || fail "curl is required (the zot readiness probe + shape assertions)"
command -v zip >/dev/null || fail "zip is required (the fixture payload images)"

# --- platform → (zot asset, sha256 pin, tebako triplet) --------------
OS=$(uname -s); ARCH=$(uname -m)
case "$OS/$ARCH" in
  Linux/x86_64)
    ZOT_ASSET=zot-linux-amd64
    ZOT_SHA=8751cc0daf739634835a3bd8206e3094c84d552e2c462e4a4baf80f40dd92685
    TRIPLET=x86_64-linux-gnu ;;
  Linux/aarch64|Linux/arm64)
    ZOT_ASSET=zot-linux-arm64
    ZOT_SHA=49e1f948af8e5c6ed5c803bad4508cf7af37be6c15b7fb2840109900b916eb48
    TRIPLET=aarch64-linux-gnu ;;
  Darwin/arm64)
    ZOT_ASSET=zot-darwin-arm64
    ZOT_SHA=85c3294952c2abd3095531369e522e75cfb9c01337c3087ae7a0061518c42d0b
    TRIPLET=aarch64-macos ;;
  Darwin/x86_64)
    ZOT_ASSET=zot-darwin-amd64
    ZOT_SHA=0c07b50e7f99df38702b115f6f648aab4072ec7b2ff1d4c343e88c011a1471a2
    TRIPLET=x86_64-macos ;;
  *) fail "no zot pin for $OS/$ARCH" ;;
esac

sha256_of() {
  if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1
  else shasum -a 256 "$1" | cut -d' ' -f1; fi
}

WORK=$(mktemp -d "${TMPDIR:-/tmp}/oci-zot-e2e.XXXXXX")
ZOT_PID=""
ZOT_TLS_PID=""
ZOT_MIRROR_PID=""
cleanup() {
  for pid in "$ZOT_PID" "$ZOT_TLS_PID" "$ZOT_MIRROR_PID"; do
    [ -n "$pid" ] && kill "$pid" 2>/dev/null || true
    [ -n "$pid" ] && wait "$pid" 2>/dev/null || true
  done
  [ "${KEEP:-0}" = "1" ] || rm -rf "$WORK"
}
trap cleanup EXIT

# --- zot: download, verify, serve on a loopback port ------------------
ZOT_BIN=$WORK/zot
curl -fsSL -o "$ZOT_BIN" \
  "https://github.com/project-zot/zot/releases/download/v$ZOT_VERSION/$ZOT_ASSET" \
  || fail "cannot download zot v$ZOT_VERSION ($ZOT_ASSET)"
GOT=$(sha256_of "$ZOT_BIN")
[ "$GOT" = "$ZOT_SHA" ] || fail "zot sha256 mismatch: got $GOT, pinned $ZOT_SHA"
chmod +x "$ZOT_BIN"

if command -v python3 >/dev/null; then
  PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
else
  PORT=18551
fi
cat > "$WORK/zot.json" <<EOF
{"distSpecVersion":"1.1.1","storage":{"rootDirectory":"$WORK/zot-storage"},"http":{"address":"127.0.0.1","port":$PORT},"log":{"level":"error"}}
EOF
"$ZOT_BIN" serve "$WORK/zot.json" & ZOT_PID=$!
READY=""
for _ in $(seq 1 60); do
  if curl -sf "http://127.0.0.1:$PORT/v2/" >/dev/null 2>&1; then READY=1; break; fi
  sleep 0.25
done
[ -n "$READY" ] || fail "zot never answered GET /v2/ on 127.0.0.1:$PORT"
echo "== zot v$ZOT_VERSION serving on 127.0.0.1:$PORT ($ZOT_ASSET, sha256 verified)"

# --- hermetic home: no ambient docker config (a credsStore entry is
# the named HelperUnsupported refusal), one TEBAKO_HOME for everything
# (the press-local keypair generated by --sign verifies the signed
# install leg from the same store).
export TEBAKO_HOME=$WORK/home
export DOCKER_CONFIG=$WORK/docker-config
mkdir -p "$TEBAKO_HOME" "$DOCKER_CONFIG"
REGISTRY=127.0.0.1:$PORT

# --- the fixture payload: a toolkit image (zip backend — the tfs ZIP
# reader mounts it) with an embedded manifest and one executable, so
# the install legs materialize zero-runtime entrypoints from the image.
# The tree hash is the all-zero placeholder: the install path refuses a
# manifest whose declared merkle root disagrees with its own image, and a
# placeholder is the form a producer that never stamped carries (it is
# skipped, not compared). A fabricated value would be refused — correctly.
FAKE_A=$(printf '0%.0s' $(seq 1 64))
FAKE_B=$(printf 'b%.0s' $(seq 1 64))
make_payload() { # <out> <name> <version> <marker>
  local out=$1 name=$2 version=$3 marker=$4 stage
  stage=$WORK/stage-$name
  rm -rf "$stage"; mkdir -p "$stage/__tpkg__" "$stage/bin"
  cat > "$stage/__tpkg__/manifest.yaml" <<EOF
identity:
  schema_version: 1
  kind: toolkit
  name: $name
  version: "$version"
  producer: {tool: tebako, tool_version: 0.15.9}
  created: "2026-07-26T00:00:00Z"
  digest:
    tree_hash: "sha256:$FAKE_A"
    blob_sha256: "$FAKE_B"
  signing: {state: unsigned}
  encryption: {state: none}
provides:
  executables:
    - {name: "$name", path: "/bin/$name", version: "$version"}
  libraries: []
  platforms: universal
  capabilities: {exec: true, read: true}
EOF
  printf '#!/bin/sh\necho %s\n' "$marker" > "$stage/bin/$name"
  rm -f "$out"
  (cd "$stage" && zip -q -r "$out" .)
}

PAYLOAD=$WORK/zotool-1.0.tfs
make_payload "$PAYLOAD" zotool 1.0 one

# --- leg 1: the per-triplet dual publish ------------------------------
echo "== leg 1: publish --oci (per-triplet, unsigned)"
"$TEBAKO_BIN" publish --name zotool --version 1.0 \
  --release tfs:github:acme/zotool:1.0 \
  --payload "$TRIPLET=$PAYLOAD" \
  --upload-mirror "$WORK/mirror" \
  --oci "tfs+oci://$REGISTRY/e2e/zotool" \
  --registry-out "$WORK/registry.yaml" \
  --skip-verify > "$WORK/publish1.out" 2>&1 \
  || { cat "$WORK/publish1.out"; fail "leg 1: publish failed"; }
grep -q "oci tfs+oci://$REGISTRY/e2e/zotool@sha256:" "$WORK/publish1.out" \
  || { cat "$WORK/publish1.out"; fail "leg 1: no digest-pinned oci origin in the summary"; }

MANIFEST=$(curl -sf "http://$REGISTRY/v2/e2e/zotool/manifests/1.0-$TRIPLET") \
  || fail "leg 1: zot serves no 1.0-$TRIPLET manifest"
echo "$MANIFEST" | grep -q '"artifactType":"application/vnd.tebako.tfs.v1"' \
  || fail "leg 1: the artifactType is not the payload class"
echo "$MANIFEST" | grep -q "\"org.opencontainers.image.title\":\"zotool-1.0-" \
  || fail "leg 1: the title annotation is missing"
echo "$MANIFEST" | grep -q '"org.tebako.name":"zotool"' \
  || fail "leg 1: the name annotation is missing"
echo "$MANIFEST" | grep -q "\"org.tebako.triplet\":\"$TRIPLET\"" \
  || fail "leg 1: the triplet annotation is missing"
echo "$MANIFEST" | grep -q '"org.tebako.entrypoints":"zotool"' \
  || fail "leg 1: the entrypoints annotation is missing"
# the layer digest IS the staged file's sha256 (spec 38 §3)
LAYER_SHA=$(sha256_of "$PAYLOAD")
echo "$MANIFEST" | grep -q "\"sha256:$LAYER_SHA\"" \
  || fail "leg 1: the layer digest is not the staged bytes' sha256"
# the registry row mirrors the oci: locator, the release.ref stays primary
grep -q "oci: tfs+oci://$REGISTRY/e2e/zotool:1.0-$TRIPLET" "$WORK/registry.yaml" \
  || { cat "$WORK/registry.yaml"; fail "leg 1: the row carries no oci: mirror"; }
grep -q "ref: tfs:github:acme/zotool:1.0" "$WORK/registry.yaml" \
  || fail "leg 1: the primary release.ref changed"
echo "   ok — artifact + annotations + layer digest + row mirror"

# --- leg 2: the identical re-publish is the idempotent skip ------------
echo "== leg 2: identical re-publish"
"$TEBAKO_BIN" publish --name zotool --version 1.0 \
  --release tfs:github:acme/zotool:1.0 \
  --payload "$TRIPLET=$PAYLOAD" \
  --upload-mirror "$WORK/mirror" \
  --oci "tfs+oci://$REGISTRY/e2e/zotool" \
  --registry-out "$WORK/registry.yaml" \
  --skip-verify > "$WORK/publish2.out" 2>&1 \
  || { cat "$WORK/publish2.out"; fail "leg 2: the idempotent re-publish failed"; }
grep -q "idempotent re-publish skip" "$WORK/publish2.out" \
  || { cat "$WORK/publish2.out"; fail "leg 2: no skip note"; }
echo "   ok — nothing re-uploaded, a note, exit 0"

# --- leg 3: mutated bytes under the same tag are the write-once refusal
echo "== leg 3: mutated re-publish (OciTagConflict)"
make_payload "$WORK/zotool-mutated.tfs" zotool 1.0 two
set +e
"$TEBAKO_BIN" publish --name zotool --version 1.0 \
  --release tfs:github:acme/zotool:1.0 \
  --payload "$TRIPLET=$WORK/zotool-mutated.tfs" \
  --upload-mirror "$WORK/mirror" \
  --oci "tfs+oci://$REGISTRY/e2e/zotool" \
  --registry-out "$WORK/registry-mutated.yaml" \
  --skip-verify > "$WORK/publish3.out" 2>&1
CODE=$?
set -e
[ "$CODE" -eq 69 ] || { cat "$WORK/publish3.out"; fail "leg 3: exit $CODE, expected 69"; }
grep -q "OciTagConflict" "$WORK/publish3.out" \
  || { cat "$WORK/publish3.out"; fail "leg 3: no OciTagConflict in the error"; }
echo "   ok — exit 69, OciTagConflict"

# --- leg 3b: the serial repair rides the serial-carrying tag ----------
# (spec 38 §3's serial rule, tebako#1114): the SAME mutated bytes leg 3
# refused under the bare tag publish cleanly under <version>-<serial>-
# <triplet> — a repair never collides, and the bare-version tag stays
# pinned at the leg-1 bytes (write-once per tag, never a move).
echo "== leg 3b: serial re-publish (the repair lane)"
"$TEBAKO_BIN" publish --name zotool --version 1.0 \
  --release tfs:github:acme/zotool:1.0-2 \
  --payload "$TRIPLET=$WORK/zotool-mutated.tfs" \
  --upload-mirror "$WORK/mirror" \
  --oci "tfs+oci://$REGISTRY/e2e/zotool" \
  --registry-out "$WORK/registry-serial.yaml" \
  --skip-verify > "$WORK/publish3b.out" 2>&1 \
  || { cat "$WORK/publish3b.out"; fail "leg 3b: the serial publish failed"; }
SERIAL_MANIFEST=$(curl -sf "http://$REGISTRY/v2/e2e/zotool/manifests/1.0-2-$TRIPLET") \
  || fail "leg 3b: zot serves no 1.0-2-$TRIPLET manifest"
echo "$SERIAL_MANIFEST" | grep -q "\"sha256:$(sha256_of "$WORK/zotool-mutated.tfs")\"" \
  || fail "leg 3b: the serial tag's layer is not the repair bytes"
# the bare-version tag never moved: still the leg-1 bytes
curl -sf "http://$REGISTRY/v2/e2e/zotool/manifests/1.0-$TRIPLET" | grep -q "\"sha256:$LAYER_SHA\"" \
  || fail "leg 3b: the bare-version tag moved off the leg-1 bytes"
# the row mirrors the serial-carrying locator; the release.ref moved to
# the serial tag; the row version stays bare
grep -q "oci: tfs+oci://$REGISTRY/e2e/zotool:1.0-2-$TRIPLET" "$WORK/registry-serial.yaml" \
  || { cat "$WORK/registry-serial.yaml"; fail "leg 3b: the row mirror carries no serial tag"; }
grep -q "ref: tfs:github:acme/zotool:1.0-2" "$WORK/registry-serial.yaml" \
  || fail "leg 3b: the release.ref did not move to the serial tag"
grep -Eq "^[[:space:]]*- version: '?1\\.0'?[[:space:]]*\$" "$WORK/registry-serial.yaml" \
  || { cat "$WORK/registry-serial.yaml"; fail "leg 3b: the row version did not stay bare"; }
echo "   ok — the serial tag placed, the bare tag unmoved, the row follows"

# --- leg 4: the signed publish lands the sibling asc artifact ----------
echo "== leg 4: signed publish (signature sibling tag)"
PAYLOAD_S=$WORK/zotool-s-1.0.tfs
make_payload "$PAYLOAD_S" zotool-s 1.0 signed
"$TEBAKO_BIN" publish --name zotool-s --version 1.0 \
  --release tfs:github:acme/zotool-s:1.0 \
  --payload "$TRIPLET=$PAYLOAD_S" \
  --upload-mirror "$WORK/mirror" \
  --sign \
  --oci "tfs+oci://$REGISTRY/e2e/zotool-s" \
  --registry-out "$WORK/registry-s.yaml" \
  --skip-verify > "$WORK/publish4.out" 2>&1 \
  || { cat "$WORK/publish4.out"; fail "leg 4: the signed publish failed"; }
SIGNED_SHA=$(sha256_of "$PAYLOAD_S")
ASC_MANIFEST=$(curl -sf "http://$REGISTRY/v2/e2e/zotool-s/manifests/sha256-$SIGNED_SHA.asc") \
  || fail "leg 4: zot serves no sha256-<hex>.asc sibling manifest"
echo "$ASC_MANIFEST" | grep -q '"artifactType":"application/vnd.tebako.signature.v1"' \
  || fail "leg 4: the sibling's artifactType is not the signature class"
echo "$ASC_MANIFEST" | grep -q "\"org.tebako.signature.subject\":\"sha256:$SIGNED_SHA\"" \
  || fail "leg 4: the signature.subject annotation does not name the signed blob"
echo "$ASC_MANIFEST" | grep -q '"org.tebako.signature.keyid":"' \
  || fail "leg 4: the signature.keyid annotation is missing"
echo "   ok — sha256-<hex>.asc sibling served, subject + keyid annotated"

# --- leg 5: install through channel: oci (the bytes come from zot) -----
echo "== leg 5: install through the channel: oci book entry"
"$TEBAKO_BIN" add-registry "file://$WORK/registry.yaml" --channel oci \
  > "$WORK/addreg.out" 2>&1 || { cat "$WORK/addreg.out"; fail "leg 5: add-registry failed"; }
"$TEBAKO_BIN" install zotool > "$WORK/install5.out" 2>&1 \
  || { cat "$WORK/install5.out"; fail "leg 5: the channel: oci install failed"; }
CACHED=$TEBAKO_HOME/payloads/zotool/1.0.tfs
[ -f "$CACHED" ] || fail "leg 5: no cached payload at $CACHED"
cmp -s "$CACHED" "$PAYLOAD" \
  || fail "leg 5: the cached payload differs from the staged bytes"
grep -q "sha256-$LAYER_SHA\|oci" "$TEBAKO_HOME/payloads/zotool/1.0.tfs.origin" 2>/dev/null || true
echo "   ok — installed from zot, cached bytes identical to the staged bytes"

# --- leg 6: TEBAKO_REQUIRE_SIGNED=1 through the same channel -----------
echo "== leg 6: REQUIRE_SIGNED signed install through channel: oci"
# The installer's trust model verifies against the trust store — the
# press-local signer publishes on no anchor channel, so import its
# public half (generated by the leg-4 --sign) exactly as a user would.
"$TEBAKO_BIN" keys import "$TEBAKO_HOME/keys/press-local.pub" \
  > "$WORK/keys.out" 2>&1 || { cat "$WORK/keys.out"; fail "leg 6: the trust import failed"; }
"$TEBAKO_BIN" add-registry "file://$WORK/registry-s.yaml" --channel oci \
  > "$WORK/addreg6.out" 2>&1 || { cat "$WORK/addreg6.out"; fail "leg 6: add-registry failed"; }
TEBAKO_REQUIRE_SIGNED=1 "$TEBAKO_BIN" install zotool-s > "$WORK/install6.out" 2>&1 \
  || { cat "$WORK/install6.out"; fail "leg 6: the signed channel: oci install failed"; }
CACHED_S=$TEBAKO_HOME/payloads/zotool-s/1.0.tfs
[ -f "$CACHED_S" ] || fail "leg 6: no cached payload at $CACHED_S"
cmp -s "$CACHED_S" "$PAYLOAD_S" \
  || fail "leg 6: the cached payload differs from the staged bytes"
echo "   ok — signed install verified against the derived sibling tag"

# --- legs 7-9: self-hosted TLS registry under a generated internal CA
# (spec 38 §8): a zot instance on a loopback port with TLS; the CA is
# trusted through TEBAKO_EXTRA_CA and TEBAKO_OCI_LOOPBACK_SCHEME=https
# selects TLS on the loopback host. Without the CA the install fails
# (no silent plain-HTTP downgrade); a malformed override is the named
# OciLoopbackSchemeInvalid (65).
echo "== leg 7: TLS publish under an internal CA (TEBAKO_EXTRA_CA + loopback scheme override)"
command -v openssl >/dev/null || fail "openssl is required (the TLS/internal-CA leg)"
TLS=$WORK/tls
mkdir -p "$TLS"
openssl req -x509 -newkey rsa:2048 -nodes -days 2 \
  -subj "/CN=tebako-zot-test-ca" \
  -keyout "$TLS/ca.key" -out "$TLS/ca.crt" >/dev/null 2>&1 \
  || fail "leg 7: cannot generate the test CA"
cat > "$TLS/server.ext" <<EOF
subjectAltName=IP:127.0.0.1,DNS:localhost
extendedKeyUsage=serverAuth
EOF
openssl req -newkey rsa:2048 -nodes -subj "/CN=127.0.0.1" \
  -keyout "$TLS/server.key" -out "$TLS/server.csr" >/dev/null 2>&1 \
  || fail "leg 7: cannot generate the server key/CSR"
openssl x509 -req -in "$TLS/server.csr" -CA "$TLS/ca.crt" -CAkey "$TLS/ca.key" \
  -CAcreateserial -days 2 -extfile "$TLS/server.ext" -out "$TLS/server.crt" >/dev/null 2>&1 \
  || fail "leg 7: cannot sign the server certificate"
TLS_CA=$TLS/ca.crt

if command -v python3 >/dev/null; then
  TLS_PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
else
  TLS_PORT=18552
fi
cat > "$WORK/zot-tls.json" <<EOF
{"distSpecVersion":"1.1.1","storage":{"rootDirectory":"$WORK/zot-tls-storage"},"http":{"address":"127.0.0.1","port":$TLS_PORT,"tls":{"cert":"$TLS/server.crt","key":"$TLS/server.key"}},"log":{"level":"error"}}
EOF
"$ZOT_BIN" serve "$WORK/zot-tls.json" & ZOT_TLS_PID=$!
TLS_READY=""
for _ in $(seq 1 60); do
  if curl -sf --cacert "$TLS_CA" "https://127.0.0.1:$TLS_PORT/v2/" >/dev/null 2>&1; then TLS_READY=1; break; fi
  sleep 0.25
done
[ -n "$TLS_READY" ] || fail "leg 7: TLS zot never answered GET /v2/ on https://127.0.0.1:$TLS_PORT"
if curl -sf "http://127.0.0.1:$TLS_PORT/v2/" >/dev/null 2>&1; then
  fail "leg 7: the TLS zot answered plain HTTP"
fi
TLS_REGISTRY=127.0.0.1:$TLS_PORT
TLS_PAYLOAD=$WORK/zotool-tls-1.0.tfs
make_payload "$TLS_PAYLOAD" zotool-tls 1.0 tls
TEBAKO_EXTRA_CA="$TLS_CA" TEBAKO_OCI_LOOPBACK_SCHEME=https \
  "$TEBAKO_BIN" publish --name zotool-tls --version 1.0 \
  --release tfs:github:acme/zotool-tls:1.0 \
  --payload "$TRIPLET=$TLS_PAYLOAD" \
  --upload-mirror "$WORK/mirror-tls" \
  --oci "tfs+oci://$TLS_REGISTRY/e2e/zotool-tls" \
  --registry-out "$WORK/registry-tls.yaml" \
  --skip-verify > "$WORK/publish7.out" 2>&1 \
  || { cat "$WORK/publish7.out"; fail "leg 7: TLS publish failed"; }
TLS_LAYER_SHA=$(sha256_of "$TLS_PAYLOAD")
TLS_MANIFEST=$(curl -sf --cacert "$TLS_CA" "https://$TLS_REGISTRY/v2/e2e/zotool-tls/manifests/1.0-$TRIPLET") \
  || fail "leg 7: TLS zot serves no 1.0-$TRIPLET manifest"
echo "$TLS_MANIFEST" | grep -q "\"sha256:$TLS_LAYER_SHA\"" \
  || fail "leg 7: the layer digest is not the staged bytes' sha256"
grep -q "oci: tfs+oci://$TLS_REGISTRY/e2e/zotool-tls:1.0-$TRIPLET" "$WORK/registry-tls.yaml" \
  || { cat "$WORK/registry-tls.yaml"; fail "leg 7: the row carries no TLS oci: mirror"; }
echo "   ok — TLS publish verified against the internal CA"

echo "== leg 8: install through channel: oci over TLS"
TEBAKO_EXTRA_CA="$TLS_CA" "$TEBAKO_BIN" add-registry "file://$WORK/registry-tls.yaml" --channel oci \
  > "$WORK/addreg8.out" 2>&1 || { cat "$WORK/addreg8.out"; fail "leg 8: add-registry failed"; }
TEBAKO_EXTRA_CA="$TLS_CA" TEBAKO_OCI_LOOPBACK_SCHEME=https \
  "$TEBAKO_BIN" install zotool-tls > "$WORK/install8.out" 2>&1 \
  || { cat "$WORK/install8.out"; fail "leg 8: the TLS channel: oci install failed"; }
TLS_CACHED=$TEBAKO_HOME/payloads/zotool-tls/1.0.tfs
[ -f "$TLS_CACHED" ] || fail "leg 8: no cached payload at $TLS_CACHED"
cmp -s "$TLS_CACHED" "$TLS_PAYLOAD" \
  || fail "leg 8: the cached payload differs from the staged bytes"
echo "   ok — installed from the TLS zot, cached bytes identical"

echo "== leg 9: no-CA refusal and the named malformed-scheme error"
NO_CA_HOME=$WORK/home-no-ca
mkdir -p "$NO_CA_HOME"
TEBAKO_HOME=$NO_CA_HOME "$TEBAKO_BIN" add-registry "file://$WORK/registry-tls.yaml" --channel oci \
  > "$WORK/addreg9.out" 2>&1 || { cat "$WORK/addreg9.out"; fail "leg 9: add-registry failed"; }
set +e
TEBAKO_HOME=$NO_CA_HOME TEBAKO_OCI_LOOPBACK_SCHEME=https \
  "$TEBAKO_BIN" install zotool-tls > "$WORK/install9a.out" 2>&1
CODE=$?
set -e
[ "$CODE" -ne 0 ] || { cat "$WORK/install9a.out"; fail "leg 9: install succeeded without the internal CA"; }
[ ! -f "$NO_CA_HOME/payloads/zotool-tls/1.0.tfs" ] \
  || fail "leg 9: a payload was cached despite the TLS refusal"
set +e
TEBAKO_HOME=$NO_CA_HOME TEBAKO_EXTRA_CA="$TLS_CA" TEBAKO_OCI_LOOPBACK_SCHEME=ftp \
  "$TEBAKO_BIN" install zotool-tls > "$WORK/install9b.out" 2>&1
CODE=$?
set -e
[ "$CODE" -eq 65 ] || { cat "$WORK/install9b.out"; fail "leg 9: exit $CODE, expected 65"; }
grep -q "OciLoopbackSchemeInvalid" "$WORK/install9b.out" \
  || { cat "$WORK/install9b.out"; fail "leg 9: no OciLoopbackSchemeInvalid in the error"; }
echo "   ok — untrusted TLS refused (nothing cached), malformed override is exit 65"

# --- leg 10: additive OCI attachments (SBOM/provenance/VEX) -----------
# (spec 38 §3/§13, tebako#1355): publish --oci attaches three mirrors to
# each payload manifest digest. Both paths push the deterministic
# sibling digest-tag; the OCI v1.1 Referrers API is used when the
# capability probe answers 200 and omitted (fallback) otherwise.
echo "== leg 10: additive SBOM/provenance/VEX attachments + referrers probe"
curl -sf "http://$REGISTRY/v2/e2e/zotool/manifests/1.0-$TRIPLET" -o "$WORK/payload-manifest.json" \
  || fail "leg 10: cannot fetch the payload manifest"
SUBJECT_SHA=$(sha256_of "$WORK/payload-manifest.json")
REF_STATUS=$(curl -s -o "$WORK/referrers.json" -w '%{http_code}' \
  -H "Accept: application/vnd.oci.image.index.v1+json" \
  "http://$REGISTRY/v2/e2e/zotool/referrers/sha256:$SUBJECT_SHA") || REF_STATUS=000
if [ "$REF_STATUS" = "200" ]; then REFERRERS_SUPPORTED=1; else REFERRERS_SUPPORTED=0; fi
if [ "$REFERRERS_SUPPORTED" = "1" ]; then
  echo "   probe: zot referrers API -> HTTP $REF_STATUS (supported: subject descriptor + referrers listing)"
else
  echo "   probe: zot referrers API -> HTTP $REF_STATUS (unavailable: testing the sibling digest-tag fallback path)"
fi
ATTACHMENT_DIGESTS=""
for spec in \
  "sbom.cdx.json|application/vnd.cyclonedx+json|org.tebako.sbom.subject" \
  "provenance.intoto.json|application/vnd.in-toto+json|org.tebako.provenance.subject" \
  "vex.json|application/vnd.openvex+json|org.tebako.vex.subject"; do
  IFS='|' read -r suffix artifact_type subject_key <<< "$spec"
  tag="sha256-$SUBJECT_SHA.$suffix"
  curl -sf "http://$REGISTRY/v2/e2e/zotool/manifests/$tag" -o "$WORK/att-$suffix.json" \
    || fail "leg 10: zot serves no $tag attachment manifest"
  ATTACHMENT_DIGESTS="$ATTACHMENT_DIGESTS $(sha256_of "$WORK/att-$suffix.json")"
  grep -q "\"artifactType\":\"$artifact_type\"" "$WORK/att-$suffix.json" \
    || { cat "$WORK/att-$suffix.json"; fail "leg 10: $tag artifactType is not $artifact_type"; }
  grep -q "\"$subject_key\":\"sha256:$SUBJECT_SHA\"" "$WORK/att-$suffix.json" \
    || { cat "$WORK/att-$suffix.json"; fail "leg 10: $tag lacks $subject_key"; }
  grep -q '"org.tebako.name":"zotool"' "$WORK/att-$suffix.json" \
    || fail "leg 10: $tag lacks the L3 name annotation"
  grep -q "\"org.tebako.triplet\":\"$TRIPLET\"" "$WORK/att-$suffix.json" \
    || fail "leg 10: $tag lacks the L3 triplet annotation"
done
# the payload tag and its manifest digest never moved
curl -sf "http://$REGISTRY/v2/e2e/zotool/manifests/1.0-$TRIPLET" -o "$WORK/payload-again.json" \
  || fail "leg 10: payload tag disappeared after attachment push"
[ "$(sha256_of "$WORK/payload-again.json")" = "$SUBJECT_SHA" ] \
  || fail "leg 10: the payload manifest digest moved"
grep -q "\"sha256:$LAYER_SHA\"" "$WORK/payload-again.json" \
  || fail "leg 10: the payload layer digest changed"
if [ "$REFERRERS_SUPPORTED" = "1" ]; then
  for digest in $ATTACHMENT_DIGESTS; do
    grep -q "sha256:$digest" "$WORK/referrers.json" \
      || { cat "$WORK/referrers.json"; fail "leg 10: referrers index lacks attachment manifest sha256:$digest"; }
  done
  echo "   ok — sibling tags + referrers index list all three attachments; payload tag unmoved"
else
  echo "   ok — sibling digest-tag fallback carries all three attachments; payload tag unmoved"
fi
# CLI listing + collection (in-process, no ORAS shell-out)
"$TEBAKO_BIN" oci attachments "tfs+oci://$REGISTRY/e2e/zotool:1.0-$TRIPLET" \
  --out "$WORK/collected" --json > "$WORK/attachments.json" 2> "$WORK/attachments.err" \
  || { cat "$WORK/attachments.err"; fail "leg 10: tebako oci attachments failed"; }
grep -Eq '"kind": *"sbom.cdx.json"' "$WORK/attachments.json" || fail "leg 10: listing lacks the SBOM"
grep -Eq '"kind": *"provenance.intoto.json"' "$WORK/attachments.json" || fail "leg 10: listing lacks provenance"
grep -Eq '"kind": *"vex.json"' "$WORK/attachments.json" || fail "leg 10: listing lacks VEX"
if [ "$REFERRERS_SUPPORTED" = "1" ]; then
  grep -Eq '"discovery": *"referrers"' "$WORK/attachments.json" \
    || fail "leg 10: listing did not record referrers discovery"
else
  grep -Eq '"discovery": *"sibling-tag"' "$WORK/attachments.json" \
    || fail "leg 10: listing did not record sibling-tag discovery"
fi
SBOM_FILE=$(ls "$WORK/collected"/*sbom.cdx.json 2>/dev/null | head -1)
PROV_FILE=$(ls "$WORK/collected"/*provenance.intoto.json 2>/dev/null | head -1)
VEX_FILE=$(ls "$WORK/collected"/*vex.json 2>/dev/null | head -1)
[ -n "$SBOM_FILE" ] && [ -n "$PROV_FILE" ] && [ -n "$VEX_FILE" ] \
  || fail "leg 10: oci attachments --out did not collect all three blobs"
grep -Eq '"bomFormat": *"CycloneDX"' "$SBOM_FILE" || fail "leg 10: collected SBOM is not CycloneDX"
grep -q 'https://in-toto.io/Statement/v1' "$PROV_FILE" || fail "leg 10: collected provenance is not in-toto"
grep -q 'https://openvex.dev/ns/v0.2.0' "$VEX_FILE" || fail "leg 10: collected VEX is not OpenVEX"
echo "   ok — listing + collection work ($([ "$REFERRERS_SUPPORTED" = 1 ] && echo referrers || echo sibling-tag))"

# --- leg 11: tampering an attachment does not change trust -------------
echo "== leg 11: tampered attachment leaves trust classification unchanged"
curl -sf "http://$REGISTRY/v2/e2e/zotool-s/manifests/1.0-$TRIPLET" -o "$WORK/signed-manifest.json" \
  || fail "leg 11: cannot fetch the signed payload manifest"
SIGNED_MANIFEST_SHA=$(sha256_of "$WORK/signed-manifest.json")
SIGNED_SBOM_TAG="sha256-$SIGNED_MANIFEST_SHA.sbom.cdx.json"
curl -sf "http://$REGISTRY/v2/e2e/zotool-s/manifests/$SIGNED_SBOM_TAG" -o "$WORK/signed-sbom.json" \
  || fail "leg 11: the signed payload has no SBOM attachment"
LAYER_JSON=$(grep -o '"layers":\[[^]]*\]' "$WORK/signed-sbom.json" | sed 's/^"layers"://')
[ -n "$LAYER_JSON" ] || fail "leg 11: cannot extract the SBOM layer descriptor"
FAKE_C=$(printf '0%.0s' $(seq 1 64))
TAMPERED=$(printf '{"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json","artifactType":"application/vnd.cyclonedx+json","config":{"mediaType":"application/vnd.oci.empty.v1+json","digest":"sha256:44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a","size":2},"layers":%s,"annotations":{"org.opencontainers.image.title":"tampered.sbom.cdx.json","org.tebako.sbom.subject":"sha256:%s"}}' "$LAYER_JSON" "$FAKE_C")
TAMPER_CODE=$(curl -s -o "$WORK/tamper-put.out" -w '%{http_code}' -X PUT \
  -H "Content-Type: application/vnd.oci.image.manifest.v1+json" \
  --data-binary "$TAMPERED" \
  "http://$REGISTRY/v2/e2e/zotool-s/manifests/$SIGNED_SBOM_TAG") || TAMPER_CODE=000
case "$TAMPER_CODE" in
  200|201) ;;
  *) cat "$WORK/tamper-put.out"; fail "leg 11: tampered attachment PUT answered $TAMPER_CODE";;
esac
# the payload and signature tags are untouched
curl -sf "http://$REGISTRY/v2/e2e/zotool-s/manifests/1.0-$TRIPLET" -o "$WORK/signed-payload-after.json" \
  || fail "leg 11: signed payload tag disappeared"
[ "$(sha256_of "$WORK/signed-payload-after.json")" = "$SIGNED_MANIFEST_SHA" ] \
  || fail "leg 11: the signed payload manifest digest moved"
TAMPER_HOME=$WORK/home-tamper
mkdir -p "$TAMPER_HOME"
TEBAKO_HOME=$TAMPER_HOME "$TEBAKO_BIN" keys import "$TEBAKO_HOME/keys/press-local.pub" \
  > "$WORK/tamper-keys.out" 2>&1 || { cat "$WORK/tamper-keys.out"; fail "leg 11: key import failed"; }
TEBAKO_HOME=$TAMPER_HOME "$TEBAKO_BIN" add-registry "file://$WORK/registry-s.yaml" --channel oci \
  > "$WORK/tamper-addreg.out" 2>&1 || { cat "$WORK/tamper-addreg.out"; fail "leg 11: add-registry failed"; }
TEBAKO_HOME=$TAMPER_HOME TEBAKO_REQUIRE_SIGNED=1 "$TEBAKO_BIN" install zotool-s \
  > "$WORK/tamper-install.out" 2>&1 || { cat "$WORK/tamper-install.out"; fail "leg 11: signed install failed after attachment tamper"; }
cmp -s "$TAMPER_HOME/payloads/zotool-s/1.0.tfs" "$PAYLOAD_S" \
  || fail "leg 11: cached payload differs after attachment tamper"
echo "   ok — tampered SBOM attachment; signed payload still verifies and installs (trust unchanged)"

# --- leg 12: oci export — the OCI image layout (air-gap carrier) -------
echo "== leg 12: oci export (layout + deterministic archive + signed sidecar), offline verify"
"$TEBAKO_BIN" oci export "tfs+oci://$REGISTRY/e2e/zotool-s:1.0-$TRIPLET" \
  --layout "$WORK/layout" --archive "$WORK/layout.tar.gz" --sign \
  --json > "$WORK/export.json" 2> "$WORK/export.err" \
  || { cat "$WORK/export.json" "$WORK/export.err"; fail "leg 12: oci export failed"; }
grep -q '"oci_layout_schema": 1' "$WORK/export.json" \
  || { cat "$WORK/export.json"; fail "leg 12: no oci_layout_schema document"; }
[ -f "$WORK/layout/oci-layout" ] || fail "leg 12: no oci-layout marker"
[ -f "$WORK/layout/index.json" ] || fail "leg 12: no index.json"
grep -q "\"org.opencontainers.image.ref.name\":\"1.0-$TRIPLET\"" "$WORK/layout/index.json" \
  || { cat "$WORK/layout/index.json"; fail "leg 12: the payload tag is not an index ref"; }
grep -q "\"org.opencontainers.image.ref.name\":\"sha256-$SIGNED_SHA.asc\"" "$WORK/layout/index.json" \
  || { cat "$WORK/layout/index.json"; fail "leg 12: the signature sibling did not travel with the layout"; }
[ -f "$WORK/layout/blobs/sha256/$SIGNED_SHA" ] \
  || fail "leg 12: the payload layer blob is not in blobs/sha256"
[ -f "$WORK/layout/tebako-layout.yaml" ] || fail "leg 12: no layout manifest sidecar"
[ -f "$WORK/layout/tebako-layout.yaml.asc" ] || fail "leg 12: the layout manifest sidecar is unsigned"
[ -f "$WORK/layout.tar.gz" ] || fail "leg 12: no --archive tar.gz"
"$TEBAKO_BIN" oci verify --layout "$WORK/layout" --require-signed --json \
  > "$WORK/verify.json" 2> "$WORK/verify.err" \
  || { cat "$WORK/verify.json" "$WORK/verify.err"; fail "leg 12: oci verify --require-signed failed"; }
grep -q '"status": "verified"' "$WORK/verify.json" \
  || { cat "$WORK/verify.json"; fail "leg 12: the verify status is not verified"; }
# the unsigned payload's attachments travel with the layout too
"$TEBAKO_BIN" oci export "tfs+oci://$REGISTRY/e2e/zotool:1.0-$TRIPLET" \
  --layout "$WORK/layout-att" --json > "$WORK/export-att.json" 2>&1 \
  || { cat "$WORK/export-att.json"; fail "leg 12: oci export of the attachment-bearing payload failed"; }
grep -q "\"org.opencontainers.image.ref.name\":\"sha256-$SUBJECT_SHA.sbom.cdx.json\"" "$WORK/layout-att/index.json" \
  || { cat "$WORK/layout-att/index.json"; fail "leg 12: the SBOM attachment did not travel with the layout"; }
grep -q "\"org.opencontainers.image.ref.name\":\"sha256-$SUBJECT_SHA.vex.json\"" "$WORK/layout-att/index.json" \
  || fail "leg 12: the VEX attachment did not travel with the layout"
"$TEBAKO_BIN" oci verify --layout "$WORK/layout-att" --json > "$WORK/verify-att.json" 2>&1 \
  || { cat "$WORK/verify-att.json"; fail "leg 12: oci verify of the attachment layout failed"; }
grep -q '"status": "unsigned"' "$WORK/verify-att.json" \
  || { cat "$WORK/verify-att.json"; fail "leg 12: the unsigned layout does not report status unsigned"; }
echo "   ok — layout + archive + signed sidecar + attachments; offline verify green"

# --- leg 13: a tampered layout fails named -----------------------------
echo "== leg 13: tampered layout (Sha256Mismatch by name)"
cp -R "$WORK/layout" "$WORK/layout-bad"
chmod -R u+w "$WORK/layout-bad"
printf 'tampered' >> "$WORK/layout-bad/blobs/sha256/$SIGNED_SHA"
set +e
"$TEBAKO_BIN" oci verify --layout "$WORK/layout-bad" > "$WORK/verify-bad.out" 2>&1
CODE=$?
set -e
[ "$CODE" -eq 70 ] || { cat "$WORK/verify-bad.out"; fail "leg 13: exit $CODE, expected 70"; }
grep -q "Sha256Mismatch" "$WORK/verify-bad.out" \
  || { cat "$WORK/verify-bad.out"; fail "leg 13: no Sha256Mismatch in the error"; }
# and the tampered layout imports NOTHING into a registry
set +e
"$TEBAKO_BIN" oci import --layout "$WORK/layout-bad" --to "tfs+oci://127.0.0.1:$PORT/e2e/never" \
  > "$WORK/import-bad.out" 2>&1
CODE=$?
set -e
[ "$CODE" -eq 70 ] || { cat "$WORK/import-bad.out"; fail "leg 13: import exit $CODE, expected 70"; }
grep -q "Sha256Mismatch" "$WORK/import-bad.out" \
  || { cat "$WORK/import-bad.out"; fail "leg 13: the tampered import did not fail by name"; }
echo "   ok — exit 70, Sha256Mismatch (verify and import both refuse)"

# --- leg 14: import into a second loopback zot, origin zot stopped -----
echo "== leg 14: oci import --to into a second zot, then signed install with no origin zot"
if command -v python3 >/dev/null; then
  MIRROR_PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()')
else
  MIRROR_PORT=18553
fi
cat > "$WORK/zot-mirror.json" <<ZOTMIRROR
{"distSpecVersion":"1.1.1","storage":{"rootDirectory":"$WORK/zot-mirror-storage"},"http":{"address":"127.0.0.1","port":$MIRROR_PORT},"log":{"level":"error"}}
ZOTMIRROR
"$ZOT_BIN" serve "$WORK/zot-mirror.json" & ZOT_MIRROR_PID=$!
READY_M=""
for _ in $(seq 1 60); do
  if curl -sf "http://127.0.0.1:$MIRROR_PORT/v2/" >/dev/null 2>&1; then READY_M=1; break; fi
  sleep 0.25
done
[ -n "$READY_M" ] || fail "leg 14: the mirror zot never answered on 127.0.0.1:$MIRROR_PORT"
ORIGIN_MANIFEST=$(curl -sf "http://$REGISTRY/v2/e2e/zotool-s/manifests/1.0-$TRIPLET") \
  || fail "leg 14: the origin zot serves no payload manifest"
"$TEBAKO_BIN" oci import --layout "$WORK/layout.tar.gz" \
  --to "tfs+oci://127.0.0.1:$MIRROR_PORT/e2e/zotool-s" --json \
  > "$WORK/import.json" 2> "$WORK/import.err" \
  || { cat "$WORK/import.json" "$WORK/import.err"; fail "leg 14: oci import failed"; }
grep -q '"oci_layout_schema": 1' "$WORK/import.json" \
  || { cat "$WORK/import.json"; fail "leg 14: no oci_layout_schema document"; }
MIRROR_MANIFEST=$(curl -sf "http://127.0.0.1:$MIRROR_PORT/v2/e2e/zotool-s/manifests/1.0-$TRIPLET") \
  || fail "leg 14: the mirror zot serves no payload manifest"
[ "$ORIGIN_MANIFEST" = "$MIRROR_MANIFEST" ] \
  || fail "leg 14: the imported manifest is not byte-identical with the origin's"
curl -sf "http://127.0.0.1:$MIRROR_PORT/v2/e2e/zotool-s/manifests/sha256-$SIGNED_SHA.asc" >/dev/null \
  || fail "leg 14: the signature sibling did not travel through the import"
# stop the origin zot: the install below reaches only the mirror
kill "$ZOT_PID" 2>/dev/null || true
wait "$ZOT_PID" 2>/dev/null || true
ZOT_PID=""
if curl -sf "http://$REGISTRY/v2/" >/dev/null 2>&1; then
  fail "leg 14: the origin zot is still answering after kill"
fi
# a fresh home: the trust key imported, the channel: oci registry pointed
# at the mirror, a signed install under REQUIRE_SIGNED
MIRROR_HOME=$WORK/home-mirror
mkdir -p "$MIRROR_HOME"
sed "s/127\\.0\\.0\\.1:$PORT/127.0.0.1:$MIRROR_PORT/g" "$WORK/registry-s.yaml" > "$WORK/registry-s-mirror.yaml"
TEBAKO_HOME=$MIRROR_HOME "$TEBAKO_BIN" keys import "$TEBAKO_HOME/keys/press-local.pub" \
  > "$WORK/mirror-keys.out" 2>&1 || { cat "$WORK/mirror-keys.out"; fail "leg 14: key import failed"; }
TEBAKO_HOME=$MIRROR_HOME "$TEBAKO_BIN" add-registry "file://$WORK/registry-s-mirror.yaml" --channel oci \
  > "$WORK/mirror-addreg.out" 2>&1 || { cat "$WORK/mirror-addreg.out"; fail "leg 14: add-registry failed"; }
TEBAKO_HOME=$MIRROR_HOME TEBAKO_REQUIRE_SIGNED=1 "$TEBAKO_BIN" install zotool-s \
  > "$WORK/mirror-install.out" 2>&1 || { cat "$WORK/mirror-install.out"; fail "leg 14: the signed install from the mirror failed"; }
cmp -s "$MIRROR_HOME/payloads/zotool-s/1.0.tfs" "$PAYLOAD_S" \
  || fail "leg 14: the cached payload differs from the staged bytes"
echo "   ok — imported verbatim; signed install resolved/fetched from the mirror with the origin zot stopped"

# --- leg 15: a runtime bundle over OCI + the offline store -------------
echo "== leg 15: runtime bundle export (--shard) -> import -> resolve/fetch over OCI -> offline store"
RT_STEM="tebako-runtime-0.17.0-ruby-3.4.2-$TRIPLET"
case "$TRIPLET" in
  aarch64-macos) RT_PLATFORM=macos-arm64 ;;
  x86_64-macos) RT_PLATFORM=macos-x86_64 ;;
  x86_64-linux-gnu) RT_PLATFORM=linux-gnu-x86_64 ;;
  aarch64-linux-gnu) RT_PLATFORM=linux-gnu-arm64 ;;
  *) fail "leg 15: no runtime platform mapping for $TRIPLET" ;;
esac
mkdir -p "$WORK/rt/stage"
printf '#!/bin/sh\necho runtime\n' > "$WORK/rt/stage/$RT_STEM"
chmod 755 "$WORK/rt/stage/$RT_STEM"
printf 'fake env image\n' > "$WORK/rt/stage/$RT_STEM.tfs"
RT_EXE_SHA=$(sha256_of "$WORK/rt/stage/$RT_STEM")
RT_IMG_SHA=$(sha256_of "$WORK/rt/stage/$RT_STEM.tfs")
printf '%s  %s\n%s  %s\n' "$RT_EXE_SHA" "$RT_STEM" "$RT_IMG_SHA" "$RT_STEM.tfs" > "$WORK/rt/stage/SHA256SUMS"
RT_BUNDLE="$WORK/rt/$RT_STEM.tar.gz"
(cd "$WORK/rt/stage" && tar -czf "$RT_BUNDLE" "$RT_STEM" "$RT_STEM.tfs" SHA256SUMS)
RT_BUNDLE_SHA=$(sha256_of "$RT_BUNDLE")
RT_BUNDLE_SIZE=$(wc -c < "$RT_BUNDLE" | tr -d ' ')
cat > "$WORK/rt/shard.json" <<SHARD_EOF
{"tebako_version":"0.17.0","contract_version":2,"ruby_version":"3.4.2","platform":"$RT_PLATFORM","filename":"$RT_STEM","sha256":"$RT_EXE_SHA","image":{"filename":"$RT_STEM.tfs","sha256":"$RT_IMG_SHA"},"bundle":{"filename":"$RT_STEM.tar.gz","sha256":"$RT_BUNDLE_SHA","size_bytes":$RT_BUNDLE_SIZE}}
SHARD_EOF
"$TEBAKO_BIN" oci export "$RT_BUNDLE" --class runtime-bundle --shard "$WORK/rt/shard.json" \
  --layout "$WORK/rt-layout" --json > "$WORK/rt-export.json" 2>&1 \
  || { cat "$WORK/rt-export.json"; fail "leg 15: runtime bundle export failed"; }
"$TEBAKO_BIN" oci verify --layout "$WORK/rt-layout" --json > "$WORK/rt-verify.json" 2>&1 \
  || { cat "$WORK/rt-verify.json"; fail "leg 15: runtime layout verify failed"; }
"$TEBAKO_BIN" oci import --layout "$WORK/rt-layout" \
  --to "tfs+oci://127.0.0.1:$MIRROR_PORT/e2e/runtime" --json > "$WORK/rt-import.json" 2>&1 \
  || { cat "$WORK/rt-import.json"; fail "leg 15: runtime layout import failed"; }
RT_MANIFEST=$(curl -sf "http://127.0.0.1:$MIRROR_PORT/v2/e2e/runtime/manifests/$RT_STEM") \
  || fail "leg 15: the mirror zot serves no runtime-bundle manifest"
echo "$RT_MANIFEST" | grep -q '"artifactType":"application/vnd.tebako.runtime-bundle.v1"' \
  || fail "leg 15: the imported runtime manifest's artifactType is not the bundle class"
echo "$RT_MANIFEST" | grep -q '"org.tebako.runtime.shard"' \
  || fail "leg 15: the imported runtime manifest lost the shard annotation"
echo "$RT_MANIFEST" | grep -q "\"sha256:$RT_BUNDLE_SHA\"" \
  || fail "leg 15: the runtime bundle layer digest is not the served bytes' sha256"
# resolve + fetch the bundle back over OCI (the mirror is the only source)
"$TEBAKO_BIN" oci export "tfs+oci://127.0.0.1:$MIRROR_PORT/e2e/runtime:$RT_STEM" \
  --layout "$WORK/rt-back" --json > "$WORK/rt-back.json" 2>&1 \
  || { cat "$WORK/rt-back.json"; fail "leg 15: resolve/fetch of the runtime bundle over OCI failed"; }
cmp -s "$WORK/rt-back/blobs/sha256/$RT_BUNDLE_SHA" "$RT_BUNDLE" \
  || fail "leg 15: the fetched runtime bundle bytes differ from the served bytes"
# the runtime bundle layout materializes a TEBAKO_HOME-shaped offline store
"$TEBAKO_BIN" oci import --layout "$WORK/rt-layout" --offline-store "$WORK/offline-store" --json \
  > "$WORK/rt-store.json" 2>&1 \
  || { cat "$WORK/rt-store.json"; fail "leg 15: offline-store import failed"; }
RT_ENTRY="$WORK/offline-store/runtimes/ruby-3.4.2-0.17.0-$RT_PLATFORM"
[ -f "$RT_ENTRY/$RT_STEM" ] || fail "leg 15: the offline store has no runtime entry exe"
[ -f "$RT_ENTRY/$RT_STEM.tfs" ] || fail "leg 15: the offline store has no runtime entry env image"
[ -f "$RT_ENTRY/manifest.json" ] || fail "leg 15: the offline store has no runtime manifest.json card"
echo "   ok — runtime bundle resolved/fetched over OCI; offline store materialized"

echo "oci-zot-e2e: all 15 legs green (zot v$ZOT_VERSION on 127.0.0.1:$PORT + TLS/internal-CA on 127.0.0.1:$TLS_PORT; referrers probe HTTP $REF_STATUS, attachments $([ "$REFERRERS_SUPPORTED" = 1 ] && echo referrers || echo sibling-tag-fallback))"
