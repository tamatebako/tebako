#!/bin/bash
# compliance-verify.sh — spec 45 §10 (tebako#1390): verify the release's
# compliance bundle OFFLINE, against the bytes the release actually
# serves, before the release counts as complete.
#
# Runs in release.yml's finalize job AFTER the compliance asset + its
# sidecar are uploaded and signed (lib/sign-release.sh) and BEFORE the
# completeness gate + monolith guard:
#
#   1. the release listing must carry the compliance asset and its
#      sidecar BY NAME (a missing bundle fails the gate by name);
#   2. the SERVED asset + sidecar are downloaded back from the release;
#      the served sidecar must name the asset and agree with the sidecar
#      finalize staged, and the served bytes must hash to it (a drifted
#      or corrupted upload fails by name);
#   3. `tebako compliance verify <served archive>` runs strictly offline
#      (no network path is linked into the verb) with the pinned CLI
#      (lib/compliance-cli.sh — the previous complete release's
#      tebako-<ver>-linux-gnu-x86_64, or the bootstrap self pin while no
#      published CLI serves the --release-assets lane yet); every digest,
#      sidecar, SBOM subject, provenance coverage, VEX derivation and
#      signature arm is checked;
#   4. a signing-armed line requires the verified bundle to report its
#      signature arms as verified (`signed: yes`); a disarmed line
#      requires `signed: no` — the bundle never silently drops its arms.
#
# Required env: TAG, VERSION, GH_TOKEN.
# Gate env:   TEBAKO_RELEASE_SIGNING_ENABLED (the signed-claim gate).
set -euo pipefail

: "${TAG:?TAG is required}"
: "${VERSION:?VERSION is required}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/release-counts.sh"
source "$SCRIPT_DIR/compliance-cli.sh"

WORK="compliance-work"
export TEBAKO_HOME="$PWD/$WORK/home"
ASSET="$(release_compliance_asset "$TAG")"

fail() {
  echo "NAMED FAILURE: $*" >&2
  exit 1
}

[ -d "$WORK" ] || fail "compliance-work is missing — lib/compliance-bundle.sh must run first (it stages the release's compliance bundle)"
[ -f "out/sidecars/$ASSET.sha256" ] || fail "out/sidecars/$ASSET.sha256 is missing — the staged compliance sidecar was not written"

# ---- 1. the release carries the compliance bundle, by name ---------------
LISTING="$WORK/assets.txt"
gh release view "$TAG" --json assets --jq '.assets[].name' > "$LISTING"
grep -Fxq "$ASSET" "$LISTING" \
  || fail "$TAG is missing the release compliance bundle asset '$ASSET' (spec 45 §10)"
grep -Fxq "$ASSET.sha256" "$LISTING" \
  || fail "$TAG is missing the compliance bundle sidecar '$ASSET.sha256' (spec 45 §10)"

# ---- 2. the served bytes match the staged sidecar -------------------------
rm -rf "$WORK/served"
mkdir -p "$WORK/served"
if ! gh release download "$TAG" --dir "$WORK/served" \
    --pattern "$ASSET" --pattern "$ASSET.sha256" --clobber >&2; then
  fail "cannot download the served compliance bundle '$ASSET' (and its sidecar) from $TAG"
fi
for served in "$ASSET" "$ASSET.sha256"; do
  [ -f "$WORK/served/$served" ] \
    || fail "$TAG lists '$served' but the download did not deliver it — the release asset is not served"
done
staged_sha=$(awk 'NR == 1 { print $1 }' "out/sidecars/$ASSET.sha256")
served_sha=$(awk 'NR == 1 { print $1 }' "$WORK/served/$ASSET.sha256")
served_name=$(awk 'NR == 1 { print $2 }' "$WORK/served/$ASSET.sha256")
[ "$served_name" = "$ASSET" ] \
  || fail "the served sidecar $ASSET.sha256 names '${served_name}', expected '$ASSET'"
[ "$served_sha" = "$staged_sha" ] \
  || fail "the served sidecar $ASSET.sha256 declares $served_sha but finalize staged $staged_sha — the compliance bundle on the release drifted"
actual_sha=$(compliance_sha256_of "$WORK/served/$ASSET")
[ "$actual_sha" = "$served_sha" ] \
  || fail "the served $ASSET hashes to $actual_sha, its sidecar declares $served_sha — upload corruption"

# ---- 3. offline verify with the pinned CLI --------------------------------
CLI="$(resolve_compliance_cli)"
echo "compliance-verify: verifying the served $ASSET offline with $CLI"
if ! VERIFY_OUT=$("$CLI" compliance verify "$WORK/served/$ASSET" 2>&1); then
  echo "$VERIFY_OUT" >&2
  fail "tebako compliance verify refused the served compliance bundle $ASSET (the named finding above is the cause)"
fi
echo "$VERIFY_OUT"
case "$VERIFY_OUT" in
  *"compliance verify: OK"*) ;;
  *) fail "tebako compliance verify did not report OK for $ASSET" ;;
esac

# ---- 4. the signed claim agrees with the signing plane ---------------------
if [ "${TEBAKO_RELEASE_SIGNING_ENABLED:-}" = "true" ]; then
  case "$VERIFY_OUT" in
    *"signed: yes"*) ;;
    *) fail "the signing plane is armed but the verified compliance bundle reports UNSIGNED — the bundle dropped its signature arms" ;;
  esac
else
  case "$VERIFY_OUT" in
    *"signed: no"*) ;;
    *) fail "the signing plane is disarmed but the compliance bundle carries signature arms — the signed claim disagrees with the gate" ;;
  esac
fi

echo "compliance-verify: OK — $TAG serves a verified compliance bundle ($ASSET, sha256 $served_sha)"
