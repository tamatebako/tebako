#!/bin/bash
# sign-release.sh — spec 09 §2: every released part ships a detached
# .asc, and the release index (SHA256SUMS, manifest.json) ships signed.
# Runs in release.yml's finalize job AFTER the per-leg uploads, the
# SHA256SUMS / manifest.json / sidecar uploads — so the release it signs
# is already byte-complete (the completeness gate then counts the .asc
# files too) — and in repair-sign.yml against an already-published tag
# whose first-contact signing failed (adds the missing .asc files only).
#
# Required env: TAG (release tag), GH_TOKEN (gh).
# Gate env: TEBAKO_RELEASE_SIGNING_ENABLED ("true" arms; anything else =
# unsigned-first, exit 0 — unsigned stays first-class, spec 09 §3).
# Armed + an empty TEBAKO_RELEASE_SIGNING_KEY is a fast NAMED failure
# (the spec 31 §5 house style: a gate that cannot run must say so).
#
# TEBAKO_RELEASE_SIGNING_KEY: base64 of the unprotected armored export
# of the release signing SUBKEY (not the root primary — a CI compromise
# costs a subkey revocation, not the root).
#
# TEBAKO_PQC_RELEASE_SIGNING_KEY (optional): base64 of the second key
# whose composite arm signs `<asset>.pqc.asc` beside every `.asc` — the
# dual-signature transition (spec 09 §5b). The classical key stays the
# one every toolchain reads; unset, the pass is exactly classical-only.
#
# The signer binary is a previous COMPLETE release's tebako-pkg (a
# partial release — one whose own finalize never uploaded SHA256SUMS —
# is skipped), pinned by name and sha256-verified against that release's
# own SHA256SUMS — a release is never the first execution of its own
# bits, and the signing tool's provenance is exactly as pinned as the
# artifacts it signs.
#
# The 51 per-asset .sha256 sidecars are NOT separately signed: each is a
# derived line of the signed SHA256SUMS (tebako#493); signing the parts
# and the sums covers them.
set -euo pipefail
: "${TAG:?TAG is required}"

# The release asset arithmetic lives in exactly one place (sourced after
# the disarmed check would be too late for the count echoes below — but the
# source itself is side-effect-free, so it is safe to do up front).
source "$(dirname "${BASH_SOURCE[0]}")/release-counts.sh"

if [ "${TEBAKO_RELEASE_SIGNING_ENABLED:-}" != "true" ]; then
  echo "release signing disarmed (TEBAKO_RELEASE_SIGNING_ENABLED != 'true') — unsigned-first (spec 09 §3)"
  exit 0
fi
if [ -z "${TEBAKO_RELEASE_SIGNING_KEY:-}" ]; then
  echo "NAMED FAILURE: TEBAKO_RELEASE_SIGNING_ENABLED=true but the TEBAKO_RELEASE_SIGNING_KEY secret is not set" >&2
  exit 1
fi

WORK=sign-work
rm -rf "$WORK"
mkdir -p "$WORK/tool" "$WORK/assets" out/signatures

# ---- the signing key -----------------------------------------------------
printf '%s' "$TEBAKO_RELEASE_SIGNING_KEY" | base64 -d > "$WORK/release-key.asc"
chmod 600 "$WORK/release-key.asc"

# ---- the second signature key (the PQC arm) ------------------------------
PQC_KEY_FILE=
if [ -n "${TEBAKO_PQC_RELEASE_SIGNING_KEY:-}" ]; then
  printf '%s' "$TEBAKO_PQC_RELEASE_SIGNING_KEY" | base64 -d > "$WORK/pqc-release-key.asc"
  chmod 600 "$WORK/pqc-release-key.asc"
  PQC_KEY_FILE="$WORK/pqc-release-key.asc"
  echo "pqc arm armed: every signed name carries a .pqc.asc beside its .asc"
else
  echo "pqc arm not armed (TEBAKO_PQC_RELEASE_SIGNING_KEY is unset) — signing classical-only"
fi

# ---- the signer: a previous COMPLETE release's tebako-pkg, pinned + verified ----
# The v2.8.x lesson: "the previous release" is not enough — a release whose
# own finalize died before its SHA256SUMS upload (a partial release) cannot
# pin the signer. Walk the release list past those to the first complete one.
PREV_TAG=
while read -r t; do
  [ "$t" = "$TAG" ] && continue
  if [ "$(gh release view "$t" --json assets --jq '[.assets[].name] | any(. == "SHA256SUMS")')" = "true" ]; then
    PREV_TAG=$t
    break
  fi
  echo "skipping partial release $t (no SHA256SUMS — its finalize never completed)"
done < <(gh release list --json tagName --limit 50 --jq '.[].tagName')
if [ -z "$PREV_TAG" ]; then
  echo "NAMED FAILURE: no complete release before $TAG to source the signing tool from" >&2
  exit 1
fi
echo "signing tool: tebako-pkg from $PREV_TAG"
gh release download "$PREV_TAG" --dir "$WORK/tool" \
  --pattern 'tebako-pkg-*-linux-gnu-x86_64' --pattern 'SHA256SUMS' --clobber
PKG=$(ls "$WORK"/tool/tebako-pkg-*-linux-gnu-x86_64)
WANT=$(grep "  $(basename "$PKG")\$" "$WORK/tool/SHA256SUMS" | cut -d' ' -f1)
if [ -z "$WANT" ]; then
  echo "NAMED FAILURE: $(basename "$PKG") is not in $PREV_TAG's SHA256SUMS" >&2
  exit 1
fi
echo "$WANT  $PKG" | sha256sum -c -
chmod +x "$PKG"

# ---- the parts to sign ---------------------------------------------------
# Everything on the release except the indexes (SHA256SUMS, manifest.json),
# the derived .sha256 sidecars, and any .asc already uploaded by an earlier
# partial signing pass — repair re-runs must be idempotent. The counts come
# from lib/release-counts.sh, the single owner of the release arithmetic,
# keyed on the same gate vars the installer legs ship on, so the count never
# drifts from the release's real content.
EXPECTED_PARTS=$(release_expected_parts)
EXPECTED_SIGS=$(release_expected_sigs)
gh release download "$TAG" --dir "$WORK/assets" --clobber
mapfile -t PARTS < <(find "$WORK/assets" -maxdepth 1 -type f \
  ! -name 'SHA256SUMS' ! -name 'manifest.json' ! -name '*.sha256' ! -name '*.asc' | sort)
if [ "${#PARTS[@]}" -ne "$EXPECTED_PARTS" ]; then
  echo "NAMED FAILURE: expected $EXPECTED_PARTS released parts to sign, found ${#PARTS[@]}" >&2
  printf '  %s\n' "${PARTS[@]}" >&2
  exit 1
fi

# ---- sign: one detached .asc per part + the two index files --------------
# --no-sums everywhere: the canonical SHA256SUMS is finalize.sh's, already
# uploaded; tebako-pkg sign must not regenerate it. In the release run the
# out/ indexes are built in-job by finalize.sh; a repair run (repair-sign.yml)
# downloads the release's own copies — byte-identical either way, so their
# .asc covers the release copies.
for f in SHA256SUMS manifest.json; do
  [ -f "out/$f" ] || gh release download "$TAG" --dir out --pattern "$f" --clobber
done
ROOT="$(pwd)"
SIGN_TOOL="$ROOT/$PKG"
CLASSICAL_KEY="$ROOT/$WORK/release-key.asc"
PQC_ARGS=()
if [ -n "$PQC_KEY_FILE" ]; then
  PQC_ARGS=(--pqc-key-file "$ROOT/$PQC_KEY_FILE")
fi
( cd "$WORK/assets" && "$SIGN_TOOL" sign --key-file "$CLASSICAL_KEY" "${PQC_ARGS[@]}" --no-sums $(for p in "${PARTS[@]}"; do basename "$p"; done) )
( cd out && "$SIGN_TOOL" sign --key-file "$CLASSICAL_KEY" "${PQC_ARGS[@]}" --no-sums SHA256SUMS manifest.json )

# ---- self-verify: every declared arm must verify TRUSTED before upload ---
# The sign flow registers the signing keys in this job's TEBAKO_HOME, so
# verify proves each key's chain resolves and checks every arm declared
# beside the artifact (classical, plus the .pqc.asc arm when armed).
( cd "$WORK/assets" && "$SIGN_TOOL" verify $(for p in "${PARTS[@]}"; do basename "$p"; done) )
( cd out && "$SIGN_TOOL" verify SHA256SUMS manifest.json )

mv "$WORK"/assets/*.asc out/signatures/
for f in out/SHA256SUMS.asc out/SHA256SUMS.pqc.asc out/manifest.json.asc out/manifest.json.pqc.asc; do
  [ -f "$f" ] && mv "$f" out/signatures/
done
COUNT=$(ls out/signatures/*.asc | wc -l)
if [ "$COUNT" -ne "$EXPECTED_SIGS" ]; then
  echo "NAMED FAILURE: expected $EXPECTED_SIGS signatures over $EXPECTED_PARTS parts + SHA256SUMS + manifest.json (classical, plus the .pqc.asc arm when armed), have $COUNT" >&2
  exit 1
fi
echo "signed: $COUNT signatures in out/signatures/"
