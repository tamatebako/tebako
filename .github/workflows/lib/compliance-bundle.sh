#!/bin/bash
# compliance-bundle.sh — spec 45 §10 (tebako#1390): build the product
# release's compliance bundle from the release's OWN published evidence
# and stage it as a write-once release asset.
#
# Runs in release.yml's finalize job AFTER lib/finalize.sh (which writes
# the per-asset sidecars) and BEFORE the sidecar upload / signing pass:
#
#   1. the release's published *.cdx.json SBOM assets are downloaded and
#      copied beside the per-asset sidecars finalize.sh staged
#      (out/sidecars/<asset>.sha256);
#   2. `tebako compliance bundle --release-assets <dir>` composes the
#      bundle: one `release-asset` subject per published SBOM, the SBOM's
#      metadata digest anchored to the asset's release sidecar
#      (compliance.json + CycloneDX SBOM(s) + provenance + advisory
#      snapshot + OpenVEX + reproducibility record + README);
#   3. the bundle is packed as the deterministic archive
#      `tebako-compliance-<VERSION>.tar.gz` (the release asset name is
#      lib/release-counts.sh's `release_compliance_asset` — one owner);
#   4. with the signing plane armed (TEBAKO_RELEASE_SIGNING_ENABLED=true)
#      the bundle is signed classical + PQC through the release signing
#      lane (the same TEBAKO_RELEASE_SIGNING_KEY /
#      TEBAKO_PQC_RELEASE_SIGNING_KEY secrets lib/sign-release.sh reads);
#      disarmed emits an UNSIGNED bundle, loudly (spec 09 §3).
#
# The staged archive + its per-asset sidecar are then uploaded write-once
# by release.yml and signed by lib/sign-release.sh like every other
# release object (spec 13 §5a's every-name rule).
#
# Required env: TAG, VERSION (tag minus v), GH_TOKEN.
# Gate env:   TEBAKO_RELEASE_SIGNING_ENABLED, TEBAKO_RELEASE_SIGNING_KEY,
#             TEBAKO_PQC_RELEASE_SIGNING_KEY.
# Optional:   SBOM_EPOCH (pins SOURCE_DATE_EPOCH — deterministic bytes),
#             TEBAKO_COMPLIANCE_CLI (rehearsal override).
set -euo pipefail

: "${TAG:?TAG is required}"
: "${VERSION:?VERSION is required}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/release-counts.sh"
source "$SCRIPT_DIR/compliance-cli.sh"

WORK="compliance-work"
export TEBAKO_HOME="$PWD/$WORK/home"
# The asset spelling is derived from the release TAG (release-counts.sh owns
# it) — the same derivation lib/release-guard.sh audits.
ASSET="$(release_compliance_asset "$TAG")"
STEM="$(release_compliance_stem "$TAG")"

fail() {
  echo "NAMED FAILURE: $*" >&2
  exit 1
}

[ -d out/sidecars ] || fail "out/sidecars is missing — lib/finalize.sh must run before the compliance bundle (it writes the per-asset sidecars the SBOMs are anchored to)"

rm -rf "$WORK"
mkdir -p "$WORK/home" "$WORK/release" out/sidecars

if [ -n "${SBOM_EPOCH:-}" ]; then
  export SOURCE_DATE_EPOCH="$SBOM_EPOCH"
fi

CLI="$(resolve_compliance_cli)"

# ---- 1. the release's published SBOMs + the staged sidecars --------------
echo "compliance-bundle: fetching the release's published *.cdx.json SBOMs from $TAG"
if ! gh release download "$TAG" --dir "$WORK/release" --pattern '*.cdx.json' --clobber >&2; then
  fail "no published *.cdx.json SBOM assets on $TAG — the release cannot carry a compliance bundle without its SBOM evidence (spec 13 §5a)"
fi
cp out/sidecars/*.sha256 "$WORK/release/"

# ---- 2. compose (+ sign when armed) --------------------------------------
BUNDLE_DIR="$WORK/$STEM"
BUNDLE_ARGS=(compliance bundle --release-assets "$WORK/release" --tag "$TAG" --out "$BUNDLE_DIR" --archive tar.gz)

if [ "${TEBAKO_RELEASE_SIGNING_ENABLED:-}" = "true" ]; then
  if [ -z "${TEBAKO_RELEASE_SIGNING_KEY:-}" ]; then
    fail "TEBAKO_RELEASE_SIGNING_ENABLED=true but the TEBAKO_RELEASE_SIGNING_KEY secret is not set"
  fi
  decode_b64() {
    printf '%s' "$2" | base64 -d > "$1" 2>/dev/null || printf '%s' "$2" | base64 -D > "$1"
  }
  decode_b64 "$WORK/release-key.asc" "$TEBAKO_RELEASE_SIGNING_KEY"
  chmod 600 "$WORK/release-key.asc"
  BUNDLE_ARGS+=(--key-file "$WORK/release-key.asc")
  if [ -n "${TEBAKO_PQC_RELEASE_SIGNING_KEY:-}" ]; then
    decode_b64 "$WORK/pqc-release-key.asc" "$TEBAKO_PQC_RELEASE_SIGNING_KEY"
    chmod 600 "$WORK/pqc-release-key.asc"
    BUNDLE_ARGS+=(--pqc-key-file "$WORK/pqc-release-key.asc")
    echo "compliance-bundle: signing classical + PQC (the release signing lane)"
  else
    echo "compliance-bundle: signing classical (TEBAKO_PQC_RELEASE_SIGNING_KEY unset — no PQC arm)"
  fi
else
  echo "compliance-bundle: release signing disarmed (TEBAKO_RELEASE_SIGNING_ENABLED != 'true') — the compliance bundle is emitted UNSIGNED, loudly (spec 09 §3)"
fi

"$CLI" "${BUNDLE_ARGS[@]}"

# ---- 3. stage the release asset + its sidecar ----------------------------
[ -f "$WORK/$STEM.tar.gz" ] || fail "the bundle run did not emit $WORK/$STEM.tar.gz"
mv "$WORK/$STEM.tar.gz" "out/$ASSET"
SHA=$(compliance_sha256_of "out/$ASSET")
echo "$SHA  $ASSET" > "out/sidecars/$ASSET.sha256"
echo "compliance-bundle: staged out/$ASSET (sha256 $SHA) + out/sidecars/$ASSET.sha256"
echo "compliance-bundle: release.yml uploads both before lib/sign-release.sh signs every release object; lib/compliance-verify.sh then verifies the SERVED bundle offline"
