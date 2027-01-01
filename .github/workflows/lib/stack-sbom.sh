#!/bin/bash
# stack-sbom.sh — spec 15 §8c.6 / spec 13 §5a (tebako#1476): one stack
# SBOM per shipped triplet, `tebako-<ver>-stack-<triplet>.cdx.json`,
# composed in the finalize job from the release's OWN published
# per-asset SBOMs (the single input set — no second inventory).
#
# Runs AFTER lib/finalize.sh (its sidecars anchor the staged bytes) and
# BEFORE lib/compliance-bundle.sh (the stack aggregate is not a
# release-asset-lane subject: its subject is tebako version × triplet,
# never an asset's digest), and before the upload / signing pass so the
# asset, its per-asset sidecar and its signature arms ride the release
# like every other object.
#
# The input set per platform is the leg's own `<stem>.cdx.sha256`
# fragments (the single owner of which SBOMs belong to a platform leg —
# the windows-arm64 leg's link unit is spelled aarch64-windows-gnu):
# each published SBOM is downloaded from the release and checked against
# the sign-then-hash fragment, so a drifted input fails NAMED. The
# document is composed by the pinned tebako CLI (lib/compliance-cli.sh,
# required to serve `sbom --stack`) with SOURCE_DATE_EPOCH = the tag
# commit's epoch (SBOM_EPOCH): a re-run on unchanged inputs reproduces it
# byte for byte, and `tebako sbom --stack` on the same per-asset SBOMs
# reproduces the published document offline.
#
# Required env: TAG, VERSION, GH_TOKEN.
# Optional:   SBOM_EPOCH (pins SOURCE_DATE_EPOCH — deterministic bytes),
#             TEBAKO_COMPLIANCE_CLI (rehearsal override), WORK (work dir).
set -euo pipefail

: "${TAG:?TAG is required}"
: "${VERSION:?VERSION is required}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/release-counts.sh"
source "$SCRIPT_DIR/sbom-names.sh"
source "$SCRIPT_DIR/compliance-cli.sh"

WORK="${WORK:-stack-work}"
export TEBAKO_HOME="$PWD/$WORK/home"
# The pinned CLI must serve the stack verb (a previous release's CLI
# only pins when it does; otherwise this release's own CLI bootstraps).
export TEBAKO_CLI_NEED="sbom --stack"

fail() {
  echo "NAMED FAILURE: $*" >&2
  exit 1
}

[ -d out/sidecars ] || fail "out/sidecars is missing — lib/finalize.sh must run before the stack SBOMs (its fragments and sidecars anchor the inputs)"

rm -rf "$WORK"
mkdir -p "$WORK/home" out/sidecars

if [ -n "${SBOM_EPOCH:-}" ]; then
  export SOURCE_DATE_EPOCH="$SBOM_EPOCH"
fi

CLI="$(resolve_compliance_cli)"

# One download for the release's published per-asset SBOMs (the same
# single-call pattern lib/compliance-bundle.sh uses — never one API call
# per asset).
mkdir -p "$WORK/release"
if ! gh release download "$TAG" --dir "$WORK/release" --pattern '*.cdx.json' --clobber >&2; then
  fail "no published *.cdx.json SBOM assets on $TAG — the stack SBOMs are composed from the release's own per-asset SBOMs (spec 13 §5a)"
fi

for platform in $(release_stack_platforms); do
  frag="fragments/frag-${platform}"
  [ -d "$frag" ] || fail "the $platform leg uploaded no frag-${platform} artifact — the stack SBOM of $platform has no per-asset inputs"
  inputs=()
  for cdxfrag in "$frag"/*.cdx.sha256; do
    [ -e "$cdxfrag" ] || continue
    stem=$(basename "$cdxfrag" .cdx.sha256)
    asset=$(sbom_asset_of_stem "$stem") \
      || fail "unclassifiable SBOM fragment $cdxfrag — the stem matches no known tool id"
    [ -f "$WORK/release/$asset" ] \
      || fail "the $TAG release does not serve $asset (a $platform per-asset SBOM) — the stack SBOM cannot be composed without its inputs"
    want=$(cat "$cdxfrag")
    actual=$(compliance_sha256_of "$WORK/release/$asset")
    [ "$actual" = "$want" ] \
      || fail "$asset hashes to $actual but the $platform leg's sign-then-hash fragment declares $want — the published SBOM drifted from the build"
    inputs+=("$WORK/release/$asset")
  done
  [ "${#inputs[@]}" -gt 0 ] || fail "the $platform leg's fragment dir carries no *.cdx.sha256 inputs"
  asset=$(release_stack_asset "$TAG" "$platform")
  "$CLI" sbom --stack --version "$VERSION" --triplet "$platform" \
    --out "out/$asset" "${inputs[@]}"
  sha=$(compliance_sha256_of "out/$asset")
  echo "$sha  $asset" > "out/sidecars/$asset.sha256"
  echo "stack-sbom: staged out/$asset (sha256 $sha) from ${#inputs[@]} per-asset SBOM(s) + out/sidecars/$asset.sha256"
done

echo "stack-sbom: stack SBOMs for $(release_stack_count) shipped triplet(s) staged"
